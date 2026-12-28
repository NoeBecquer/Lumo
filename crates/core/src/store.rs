use std::{net::SocketAddrV4, path::Path};

use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
};

use crate::{DeviceMode, DevicePatch, DiscoveredDevice, Error, MacAddress, Room, Settings};

#[derive(Clone)]
pub struct Store {
    pool: SqlitePool,
}

pub(crate) struct RegisteredDevice {
    pub id: MacAddress,
    pub endpoint: SocketAddrV4,
    pub name: Option<String>,
    pub room_id: Option<i64>,
}

type DeviceRow = (String, String, Option<String>, Option<i64>);

impl TryFrom<DeviceRow> for RegisteredDevice {
    type Error = Error;

    fn try_from((mac, endpoint, name, room_id): DeviceRow) -> Result<Self, Error> {
        Ok(Self {
            id: mac
                .parse()
                .map_err(|_| Error::InvalidRecord("MAC address"))?,
            endpoint: endpoint
                .parse()
                .map_err(|_| Error::InvalidRecord("device endpoint"))?,
            name,
            room_id,
        })
    }
}

impl Store {
    pub async fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await?;
        let mut transaction = pool.begin().await?;
        sqlx::raw_sql(include_str!("../schema.sql"))
            .execute(&mut *transaction)
            .await?;
        transaction.commit().await?;
        Ok(Self { pool })
    }

    pub async fn settings(&self) -> Result<Settings, Error> {
        let stored: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE id = 1")
            .fetch_optional(&self.pool)
            .await?;
        stored.map_or_else(
            || Ok(Settings::default()),
            |value| Ok(serde_json::from_str(&value)?),
        )
    }

    pub async fn save_settings(&self, settings: &Settings) -> Result<(), Error> {
        settings.validate()?;
        sqlx::query("INSERT INTO settings (id, value) VALUES (1, ?) ON CONFLICT(id) DO UPDATE SET value = excluded.value")
            .bind(serde_json::to_string(settings)?)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub(crate) async fn register(
        &self,
        mode: DeviceMode,
        device: DiscoveredDevice,
    ) -> Result<bool, Error> {
        let result = sqlx::query(
            "INSERT INTO devices (mode, mac, endpoint) VALUES (?, ?, ?)
             ON CONFLICT(mode, mac) DO UPDATE SET endpoint = excluded.endpoint
             WHERE devices.endpoint <> excluded.endpoint",
        )
        .bind(mode.as_str())
        .bind(device.mac.to_string())
        .bind(device.endpoint.to_string())
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() != 0)
    }

    pub(crate) async fn devices(&self, mode: DeviceMode) -> Result<Vec<RegisteredDevice>, Error> {
        sqlx::query_as::<_, DeviceRow>(
            "SELECT mac, endpoint, name, room_id FROM devices WHERE mode = ? ORDER BY mac",
        )
        .bind(mode.as_str())
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(RegisteredDevice::try_from)
        .collect()
    }

    pub(crate) async fn device(
        &self,
        mode: DeviceMode,
        id: MacAddress,
    ) -> Result<RegisteredDevice, Error> {
        let row: DeviceRow = sqlx::query_as(
            "SELECT mac, endpoint, name, room_id FROM devices WHERE mode = ? AND mac = ?",
        )
        .bind(mode.as_str())
        .bind(id.to_string())
        .fetch_optional(&self.pool)
        .await?
        .ok_or(Error::NotFound("device"))?;
        row.try_into()
    }

    pub(crate) async fn patch_device(
        &self,
        mode: DeviceMode,
        id: MacAddress,
        patch: DevicePatch,
    ) -> Result<RegisteredDevice, Error> {
        let mut transaction = self.pool.begin().await?;
        if let Some(Some(room_id)) = patch.room_id {
            let exists: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM rooms WHERE mode = ? AND id = ?)")
                    .bind(mode.as_str())
                    .bind(room_id)
                    .fetch_one(&mut *transaction)
                    .await?;
            if !exists {
                return Err(Error::NotFound("room"));
            }
        }
        let row: DeviceRow = sqlx::query_as(
            "UPDATE devices SET name = COALESCE(?, name), room_id = CASE WHEN ? THEN ? ELSE room_id END
             WHERE mode = ? AND mac = ? RETURNING mac, endpoint, name, room_id",
        )
        .bind(patch.name.as_deref())
        .bind(patch.room_id.is_some())
        .bind(patch.room_id.flatten())
        .bind(mode.as_str())
        .bind(id.to_string())
        .fetch_optional(&mut *transaction)
        .await?
        .ok_or(Error::NotFound("device"))?;
        transaction.commit().await?;
        row.try_into()
    }

    pub(crate) async fn rooms(&self, mode: DeviceMode) -> Result<Vec<Room>, Error> {
        let rows: Vec<(i64, String)> =
            sqlx::query_as("SELECT id, name FROM rooms WHERE mode = ? ORDER BY id")
                .bind(mode.as_str())
                .fetch_all(&self.pool)
                .await?;
        Ok(rows
            .into_iter()
            .map(|(id, name)| Room { id, name })
            .collect())
    }

    pub(crate) async fn create_room(&self, mode: DeviceMode, name: &str) -> Result<Room, Error> {
        let id = sqlx::query_scalar("INSERT INTO rooms (mode, name) VALUES (?, ?) RETURNING id")
            .bind(mode.as_str())
            .bind(name)
            .fetch_one(&self.pool)
            .await?;
        Ok(Room {
            id,
            name: name.into(),
        })
    }

    pub(crate) async fn rename_room(
        &self,
        mode: DeviceMode,
        id: i64,
        name: &str,
    ) -> Result<Room, Error> {
        let id =
            sqlx::query_scalar("UPDATE rooms SET name = ? WHERE mode = ? AND id = ? RETURNING id")
                .bind(name)
                .bind(mode.as_str())
                .bind(id)
                .fetch_optional(&self.pool)
                .await?
                .ok_or(Error::NotFound("room"))?;
        Ok(Room {
            id,
            name: name.into(),
        })
    }

    pub(crate) async fn delete_room(&self, mode: DeviceMode, id: i64) -> Result<(), Error> {
        let result = sqlx::query("DELETE FROM rooms WHERE mode = ? AND id = ?")
            .bind(mode.as_str())
            .bind(id)
            .execute(&self.pool)
            .await?;
        if result.rows_affected() == 0 {
            return Err(Error::NotFound("room"));
        }
        Ok(())
    }

    pub(crate) async fn room_members(
        &self,
        mode: DeviceMode,
        id: i64,
    ) -> Result<Vec<MacAddress>, Error> {
        let mut transaction = self.pool.begin().await?;
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM rooms WHERE mode = ? AND id = ?)")
                .bind(mode.as_str())
                .bind(id)
                .fetch_one(&mut *transaction)
                .await?;
        if !exists {
            return Err(Error::NotFound("room"));
        }
        let macs: Vec<String> = sqlx::query_scalar(
            "SELECT mac FROM devices WHERE mode = ? AND room_id = ? ORDER BY mac",
        )
        .bind(mode.as_str())
        .bind(id)
        .fetch_all(&mut *transaction)
        .await?;
        transaction.commit().await?;
        macs.iter()
            .map(|mac| mac.parse().map_err(|_| Error::InvalidRecord("MAC address")))
            .collect()
    }
}
