//! Thread-safe room (channel) registry and lifecycle manager.

use crate::channel::{Channel, Client};
use crate::util::error::DaianaError;
use crate::util::time::get_current_time_in_seconds;
use dashmap::DashMap;
use uuid::Uuid;

/// Thread-safe manager holding all active channels in memory with sharded concurrency.
#[derive(Debug)]
pub struct ChannelManager {
    /// Sharded concurrent map of room UUIDs to [`Channel`] instances.
    pub channels: DashMap<Uuid, Channel>,
    /// Shared concurrent map of temp Uuid mapped to the real Uuid
    pub temp_ids: DashMap<Uuid, Uuid>,
    /// Maximum number of concurrent clients allowed per room.
    pub max_clients_on_room: u16,
}

impl Default for ChannelManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ChannelManager {
    /// Creates a new [`ChannelManager`], reading `MAX_CLIENTS_ON_CHANNEL` from the environment (default: 5).
    pub fn new() -> Self {
        Self {
            channels: DashMap::new(),
            temp_ids: DashMap::new(),
            max_clients_on_room: std::env::var("MAX_CLIENTS_ON_CHANNEL")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(5),
        }
    }

    /// Creates a new empty room with a randomly generated UUID and registers it.
    ///
    /// Returns the generated room [`Uuid`].
    pub fn create_channel(&self) -> Uuid {
        let id = Uuid::new_v4();
        let channel = Channel::new(id);
        self.channels.insert(id, channel);
        id
    }

    /// Checks if a room with the specified UUID (or a valid single-use temporary UUID) currently exists.
    pub fn channel_exists(&self, id: Uuid) -> bool {
        if self.channels.contains_key(&id) {
            return true;
        }

        if let Some(real_id) = self.temp_ids.get(&id) {
            return self.channels.contains_key(&*real_id);
        }

        false
    }

    /// Marks a channel as active by resetting its inactivity timestamp to 0.
    pub fn mark_channel_as_active(&self, id: Uuid) -> Result<(), DaianaError> {
        if let Some(mut channel) = self.channels.get_mut(&id) {
            channel.time_without_clients = 0;
            Ok(())
        } else {
            Err(DaianaError::InvalidRoomId)
        }
    }

    /// Marks a channel as inactive by recording the current timestamp.
    pub fn mark_channel_as_not_active(&self, id: Uuid) -> Result<(), DaianaError> {
        if let Some(mut channel) = self.channels.get_mut(&id) {
            channel.time_without_clients = get_current_time_in_seconds();
            Ok(())
        } else {
            Err(DaianaError::InvalidRoomId)
        }
    }

    /// Creates a single-use temporary UUID that maps to an existing room.
    pub fn create_temp_uuid(&self, id: Uuid) -> Result<Uuid, DaianaError> {
        if self.channels.contains_key(&id) {
            let uuid = Uuid::new_v4();
            self.temp_ids.insert(uuid, id);
            Ok(uuid)
        } else {
            Err(DaianaError::InvalidRoomId)
        }
    }

    /// Adds a connected [`Client`] to the specified room (accepting either a normal room UUID
    /// or a single-use temporary UUID, which is atomically consumed).
    ///
    /// Returns the resolved real room [`Uuid`] on success,
    /// [`DaianaError::MaximumClientsReached`] if the room is at capacity,
    /// or [`DaianaError::InvalidRoomId`] if the room does not exist.
    pub fn insert_client(&self, id: Uuid, client: Client) -> Result<Uuid, DaianaError> {
        let (uuid, was_temp) = match self.temp_ids.remove(&id) {
            Some((_, original)) => (original, true),
            None => (id, false),
        };

        if let Some(mut channel) = self.channels.get_mut(&uuid) {
            if channel.clients.len() >= self.max_clients_on_room as usize {
                if was_temp {
                    self.temp_ids.insert(id, uuid);
                }
                return Err(DaianaError::MaximumClientsReached);
            }

            if channel.time_without_clients != 0 {
                channel.time_without_clients = 0;
            }

            channel.clients.push(client);
            Ok(uuid)
        } else {
            Err(DaianaError::InvalidRoomId)
        }
    }

    /// Retrieves a cloned list of all [`Client`]s currently in the room.
    pub fn get_clients(&self, id: Uuid) -> Result<Vec<Client>, DaianaError> {
        if let Some(channel) = self.channels.get(&id) {
            Ok(channel.clients.clone())
        } else {
            Err(DaianaError::InvalidRoomId)
        }
    }

    /// Removes a client by UUID from the specified room.
    ///
    /// If the room becomes empty, its inactivity timer is started.
    pub fn remove_client(&self, channel_id: Uuid, client_id: Uuid) -> Result<(), DaianaError> {
        if let Some(mut channel) = self.channels.get_mut(&channel_id) {
            channel.clients.retain(|client| client.id != client_id);

            if channel.clients.is_empty() {
                channel.time_without_clients = get_current_time_in_seconds();
            }
            Ok(())
        } else {
            Err(DaianaError::InvalidRoomId)
        }
    }

    /// Removes empty rooms whose inactivity duration exceeds `timeout_seconds`.
    pub fn clean_empty_channels(&self, timeout_seconds: u64) {
        let current_time = get_current_time_in_seconds();

        self.channels.retain(|_id, channel| {
            if !channel.clients.is_empty() {
                return true;
            }

            let time_empty = current_time.saturating_sub(channel.time_without_clients);

            let keep = time_empty < timeout_seconds;
            if !keep {
                log::debug!(
                    "Removing empty channel {} after {} seconds of inactivity",
                    channel.id,
                    time_empty
                );
            }
            keep
        });

        self.temp_ids
            .retain(|_temp_id, real_id| self.channels.contains_key(real_id));
    }

    /// Retrieves a specific client from a room by client UUID.
    pub fn get_client(
        &self,
        channel_id: Uuid,
        client_id: Uuid,
    ) -> Result<Option<Client>, DaianaError> {
        if let Some(channel) = self.channels.get(&channel_id) {
            let client = channel.clients.iter().find(|c| c.id == client_id).cloned();
            Ok(client)
        } else {
            Err(DaianaError::InvalidRoomId)
        }
    }

    /// Checks if a client with the given UUID exists in the specified room.
    pub fn client_exists(&self, channel_id: Uuid, client_id: Uuid) -> Result<bool, DaianaError> {
        if let Some(channel) = self.channels.get(&channel_id) {
            let exists = channel.clients.iter().any(|c| c.id == client_id);
            Ok(exists)
        } else {
            Err(DaianaError::InvalidRoomId)
        }
    }

    /// Clears all clients from a room and starts its inactivity timer.
    pub fn clear_clients(&self, channel_id: Uuid) -> Result<(), DaianaError> {
        if let Some(mut channel) = self.channels.get_mut(&channel_id) {
            channel.clients.clear();
            channel.time_without_clients = get_current_time_in_seconds();

            Ok(())
        } else {
            Err(DaianaError::InvalidRoomId)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_and_check_channel() {
        let manager = ChannelManager::new();
        let room_id = manager.create_channel();

        assert!(manager.channel_exists(room_id));
        assert!(!manager.channel_exists(Uuid::new_v4()));
    }

    #[test]
    fn test_channel_active_status() {
        let manager = ChannelManager::new();
        let room_id = manager.create_channel();

        assert!(manager.mark_channel_as_active(room_id).is_ok());
        assert!(manager.mark_channel_as_not_active(room_id).is_ok());

        let fake_id = Uuid::new_v4();
        assert!(manager.mark_channel_as_active(fake_id).is_err());
        assert!(manager.mark_channel_as_not_active(fake_id).is_err());
    }

    #[test]
    fn test_operations_on_nonexistent_room() {
        let manager = ChannelManager::new();
        let fake_id = Uuid::new_v4();
        let client_id = Uuid::new_v4();

        assert!(matches!(
            manager.get_clients(fake_id),
            Err(DaianaError::InvalidRoomId)
        ));
        assert!(matches!(
            manager.get_client(fake_id, client_id),
            Err(DaianaError::InvalidRoomId)
        ));
        assert!(matches!(
            manager.client_exists(fake_id, client_id),
            Err(DaianaError::InvalidRoomId)
        ));
        assert!(matches!(
            manager.remove_client(fake_id, client_id),
            Err(DaianaError::InvalidRoomId)
        ));
        assert!(matches!(
            manager.clear_clients(fake_id),
            Err(DaianaError::InvalidRoomId)
        ));
    }

    #[test]
    fn test_temp_uuid_lifecycle_and_cleanup() {
        let manager = ChannelManager::new();
        let room_id = manager.create_channel();

        let temp_id = manager
            .create_temp_uuid(room_id)
            .expect("Should create temp UUID for existing room");
        assert_ne!(temp_id, room_id);
        assert!(manager.channel_exists(temp_id));

        assert!(matches!(
            manager.create_temp_uuid(Uuid::new_v4()),
            Err(DaianaError::InvalidRoomId)
        ));

        // Cleaning up empty rooms immediately (timeout 0) should also remove orphaned temp UUIDs.
        manager.clean_empty_channels(0);
        assert!(!manager.channel_exists(room_id));
        assert!(!manager.channel_exists(temp_id));
        assert!(manager.temp_ids.is_empty());
    }
}
