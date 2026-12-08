use actix_web::{App, test, web};
use daiana::{AppState, service};
use serde_json::Value;
use uuid::Uuid;

#[actix_web::test]
async fn test_health_endpoint() {
    let app =
        test::init_service(App::new().service(service::health::endpoints(web::scope("")))).await;

    let req = test::TestRequest::get().uri("/").to_request();
    let resp = test::call_service(&app, req).await;

    assert!(resp.status().is_success());
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["ping"], "pong");
    assert!(body["version"].is_string());
}

#[actix_web::test]
async fn test_create_room_endpoint() {
    let app_state = web::Data::new(AppState::default());

    let app = test::init_service(
        App::new()
            .app_data(app_state.clone())
            .service(service::room::endpoints(web::scope("/room"))),
    )
    .await;

    let req = test::TestRequest::post().uri("/room/").to_request();
    let resp = test::call_service(&app, req).await;

    assert!(resp.status().is_success());
    let body: Value = test::read_body_json(resp).await;
    let room_id_str = body["id"].as_str().expect("Room ID should be a string");
    let room_uuid = Uuid::parse_str(room_id_str).expect("Room ID should be a valid UUID");

    assert!(app_state.channel_manager.channel_exists(room_uuid));
}

#[actix_web::test]
async fn test_connect_to_invalid_room_uuid() {
    let app_state = web::Data::new(AppState::default());

    let app = test::init_service(
        App::new()
            .app_data(app_state)
            .service(service::room::endpoints(web::scope("/room"))),
    )
    .await;

    let req = test::TestRequest::get()
        .uri("/room/invalid-uuid")
        .to_request();
    let resp = test::call_service(&app, req).await;

    assert_eq!(resp.status(), actix_web::http::StatusCode::NOT_FOUND);
}

#[actix_web::test]
async fn test_connect_to_nonexistent_room() {
    let app_state = web::Data::new(AppState::default());

    let app = test::init_service(
        App::new()
            .app_data(app_state)
            .service(service::room::endpoints(web::scope("/room"))),
    )
    .await;

    let random_uuid = Uuid::new_v4();
    let req = test::TestRequest::get()
        .uri(&format!("/room/{}", random_uuid))
        .to_request();
    let resp = test::call_service(&app, req).await;

    assert_eq!(resp.status(), actix_web::http::StatusCode::NOT_FOUND);
}

#[actix_web::test]
async fn test_single_use_temp_uuid_works_like_normal_room_uuid() {
    use actix_web::HttpServer;
    use bytes::Bytes;
    use daiana::packet::{WsInPacket, WsPacket};
    use futures_util::{SinkExt, StreamExt};
    use std::net::TcpListener;
    use std::time::Duration;
    use tokio::time::timeout;
    use tokio_tungstenite::{connect_async, tungstenite::Message};

    let listener = TcpListener::bind("127.0.0.1:0").expect("Failed to bind ephemeral port");
    let addr = listener.local_addr().unwrap();

    let app_state = web::Data::new(AppState::default());
    let server_state = app_state.clone();

    let server = HttpServer::new(move || {
        App::new()
            .app_data(server_state.clone())
            .service(service::room::endpoints(web::scope("/room")))
    })
    .listen(listener)
    .expect("Failed to listen")
    .run();

    let server_handle = server.handle();
    let server_task = actix_web::rt::spawn(server);

    // 1. Create a room via HTTP POST /room/
    let http_client = reqwest::Client::new();
    let resp = http_client
        .post(format!("http://{}/room/", addr))
        .send()
        .await
        .expect("POST /room/ failed");
    assert!(resp.status().is_success());
    let body: Value = resp.json().await.expect("Invalid JSON");
    let room_id = body["id"].as_str().unwrap().to_string();

    // 2. Connect Client A using the normal room UUID
    let (mut ws_a, _) = connect_async(format!("ws://{}/room/{}", addr, room_id))
        .await
        .expect("Client A failed to connect");

    // 3. Client A requests a single-use temp UUID
    ws_a.send(Message::Binary(WsInPacket::CreateTempCode {}.to_bytes()))
        .await
        .expect("Failed to send CreateTempCode");

    let temp_code = match timeout(Duration::from_secs(2), ws_a.next())
        .await
        .expect("Timed out waiting for TempCodeResponse")
        .expect("Stream ended")
        .expect("WS error")
    {
        Message::Binary(bytes) => match WsPacket::from_bytes(bytes).expect("Invalid packet") {
            WsPacket::TempCodeResponse { code } => code,
            other => panic!("Expected TempCodeResponse, got {:?}", other),
        },
        other => panic!("Expected binary message, got {:?}", other),
    };

    assert_ne!(temp_code.to_string(), room_id);

    // 4. Connect Client B using the single-use temp UUID just like a normal room UUID
    let (mut ws_b, _) = connect_async(format!("ws://{}/room/{}", addr, temp_code))
        .await
        .expect("Client B failed to connect with temp UUID");

    // Client A should receive ClientConnected for Client B
    let client_b_id = match timeout(Duration::from_secs(2), ws_a.next())
        .await
        .expect("Timed out waiting for Client A peer notification")
        .expect("Stream ended")
        .expect("WS error")
    {
        Message::Binary(bytes) => match WsPacket::from_bytes(bytes).expect("Invalid packet") {
            WsPacket::ClientConnected { client_id } => client_id,
            other => panic!("Expected ClientConnected on A, got {:?}", other),
        },
        other => panic!("Expected binary message, got {:?}", other),
    };

    // Client B should be synced with Client A's UUID
    let client_a_id = match timeout(Duration::from_secs(2), ws_b.next())
        .await
        .expect("Timed out waiting for Client B sync")
        .expect("Stream ended")
        .expect("WS error")
    {
        Message::Binary(bytes) => match WsPacket::from_bytes(bytes).expect("Invalid packet") {
            WsPacket::ClientConnected { client_id } => client_id,
            other => panic!("Expected ClientConnected on B, got {:?}", other),
        },
        other => panic!("Expected binary message, got {:?}", other),
    };

    // 5. Reusing the same single-use temp UUID must fail with 404
    let reuse_result = connect_async(format!("ws://{}/room/{}", addr, temp_code)).await;
    assert!(
        reuse_result.is_err(),
        "Single-use temp UUID should not allow a second connection"
    );

    // 6. Client B (joined via temp UUID) can broadcast to Client A
    let broadcast_payload = Bytes::from_static(b"hello from temp uuid");
    ws_b.send(Message::Binary(
        WsInPacket::Broadcast {
            payload: broadcast_payload.clone(),
        }
        .to_bytes(),
    ))
    .await
    .expect("Client B failed to broadcast");

    match timeout(Duration::from_secs(2), ws_a.next())
        .await
        .expect("Timed out waiting for broadcast on A")
        .expect("Stream ended")
        .expect("WS error")
    {
        Message::Binary(bytes) => match WsPacket::from_bytes(bytes).expect("Invalid packet") {
            WsPacket::Message { sender_id, payload } => {
                assert_eq!(sender_id, client_b_id);
                assert_eq!(payload, broadcast_payload);
            }
            other => panic!("Expected Message on A, got {:?}", other),
        },
        other => panic!("Expected binary message, got {:?}", other),
    }

    // 7. Client B can unicast to Client A
    let unicast_payload = Bytes::from_static(b"private from temp uuid");
    ws_b.send(Message::Binary(
        WsInPacket::Unicast {
            target_id: client_a_id,
            payload: unicast_payload.clone(),
        }
        .to_bytes(),
    ))
    .await
    .expect("Client B failed to unicast");

    match timeout(Duration::from_secs(2), ws_a.next())
        .await
        .expect("Timed out waiting for unicast on A")
        .expect("Stream ended")
        .expect("WS error")
    {
        Message::Binary(bytes) => match WsPacket::from_bytes(bytes).expect("Invalid packet") {
            WsPacket::Message { sender_id, payload } => {
                assert_eq!(sender_id, client_b_id);
                assert_eq!(payload, unicast_payload);
            }
            other => panic!("Expected Message on A, got {:?}", other),
        },
        other => panic!("Expected binary message, got {:?}", other),
    }

    // 8. Client B (joined via temp UUID) can also generate another temp UUID
    ws_b.send(Message::Binary(WsInPacket::CreateTempCode {}.to_bytes()))
        .await
        .expect("Client B failed to request CreateTempCode");

    let temp_code_2 = match timeout(Duration::from_secs(2), ws_b.next())
        .await
        .expect("Timed out waiting for TempCodeResponse on B")
        .expect("Stream ended")
        .expect("WS error")
    {
        Message::Binary(bytes) => match WsPacket::from_bytes(bytes).expect("Invalid packet") {
            WsPacket::TempCodeResponse { code } => code,
            other => panic!("Expected TempCodeResponse on B, got {:?}", other),
        },
        other => panic!("Expected binary message, got {:?}", other),
    };

    // 9. Client C can connect using temp_code_2
    let (mut ws_c, _) = connect_async(format!("ws://{}/room/{}", addr, temp_code_2))
        .await
        .expect("Client C failed to connect with second temp UUID");

    // Drain ClientConnected for C on A
    match timeout(Duration::from_secs(2), ws_a.next())
        .await
        .expect("Timed out waiting for C connected on A")
        .expect("Stream ended")
        .expect("WS error")
    {
        Message::Binary(bytes) => {
            assert!(matches!(
                WsPacket::from_bytes(bytes).unwrap(),
                WsPacket::ClientConnected { .. }
            ));
        }
        other => panic!("Expected binary message, got {:?}", other),
    }

    // 10. Disconnecting Client B notifies Client A with ClientDisconnected
    ws_b.close(None).await.expect("Failed to close Client B");

    match timeout(Duration::from_secs(2), ws_a.next())
        .await
        .expect("Timed out waiting for ClientDisconnected on A")
        .expect("Stream ended")
        .expect("WS error")
    {
        Message::Binary(bytes) => match WsPacket::from_bytes(bytes).expect("Invalid packet") {
            WsPacket::ClientDisconnected { client_id } => {
                assert_eq!(client_id, client_b_id);
            }
            other => panic!("Expected ClientDisconnected on A, got {:?}", other),
        },
        other => panic!("Expected binary message, got {:?}", other),
    }

    let _ = ws_c.close(None).await;
    let _ = ws_a.close(None).await;

    server_handle.stop(true).await;
    let _ = server_task.await;
}
