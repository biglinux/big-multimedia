//! The radio stations a person saved.

use rusqlite::{Connection, OptionalExtension, params};

use crate::db::models::RadioStation;

/// Save a station at the end of the list, ignoring one already saved.
///
/// # Errors
///
/// SQLite refuses a statement.
pub fn insert_radio_station(
    conn: &Connection,
    name: &str,
    url: &str,
    favicon: &str,
    group_name: &str,
) -> crate::Result<i64> {
    let pos: i64 = conn.query_row(
        "SELECT COALESCE(MAX(position), -1) + 1 FROM radio_stations",
        [],
        |r| r.get(0),
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO radio_stations (name, url, favicon, group_name, position) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![name, url, favicon, group_name, pos],
    )?;
    Ok(conn.last_insert_rowid())
}

/// The saved stations in their order; a row that does not decode is skipped.
///
/// # Errors
///
/// SQLite refuses the query.
pub fn get_all_radio_stations(conn: &Connection) -> crate::Result<Vec<RadioStation>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, url, favicon, group_name FROM radio_stations ORDER BY position, id",
    )?;
    let stations = crate::db::decoded_rows(stmt.query_map([], |row| {
        Ok(RadioStation {
            id: row.get(0)?,
            name: row.get(1)?,
            url: row.get(2)?,
            favicon: row.get(3)?,
            group_name: row.get(4)?,
        })
    })?)?;
    Ok(stations)
}

/// Delete the saved station with `station_id` and return it with its position,
/// for [`restore_radio_station`]; `None` when there is none.
///
/// # Errors
///
/// SQLite refuses the statement.
pub fn delete_radio_station(
    conn: &Connection,
    station_id: i64,
) -> crate::Result<Option<(RadioStation, i64)>> {
    let removed = conn
        .query_row(
            "DELETE FROM radio_stations WHERE id = ?1
             RETURNING id, name, url, favicon, group_name, position",
            params![station_id],
            |row| {
                Ok((
                    RadioStation {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        url: row.get(2)?,
                        favicon: row.get(3)?,
                        group_name: row.get(4)?,
                    },
                    row.get(5)?,
                ))
            },
        )
        .optional()?;
    Ok(removed)
}

/// Save again, where it was, a station [`delete_radio_station`] returned. One
/// saved with the same address meanwhile stays.
///
/// # Errors
///
/// SQLite refuses the statement.
pub fn restore_radio_station(
    conn: &Connection,
    station: &RadioStation,
    position: i64,
) -> crate::Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO radio_stations (id, name, url, favicon, group_name, position) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![station.id, station.name, station.url, station.favicon, station.group_name, position],
    )?;
    Ok(())
}
