use super::setup_db;
use crate::db::queries_advanced::{
    delete_radio_station, get_all_radio_stations, insert_radio_station, restore_radio_station,
};

#[test]
fn insert_and_get_radio_stations() {
    let conn = setup_db();
    insert_radio_station(
        &conn,
        "Test FM",
        "http://stream.example.com",
        "icon.png",
        "Rock",
    )
    .unwrap();

    let stations = get_all_radio_stations(&conn).unwrap();
    assert_eq!(stations.len(), 1);
    assert_eq!(stations[0].name, "Test FM");
    assert_eq!(stations[0].group_name, "Rock");
}

#[test]
fn removed_radio_station_comes_back_in_its_place() {
    let conn = setup_db();
    for name in ["A", "B", "C"] {
        insert_radio_station(&conn, name, &format!("http://{name}"), "", "").unwrap();
    }
    let names = || -> Vec<String> {
        let stations = get_all_radio_stations(&conn).unwrap();
        stations.into_iter().map(|station| station.name).collect()
    };
    let id = get_all_radio_stations(&conn).unwrap()[1].id;

    let (station, position) = delete_radio_station(&conn, id).unwrap().unwrap();
    assert_eq!(names(), ["A", "C"]);
    assert!(delete_radio_station(&conn, id).unwrap().is_none());

    restore_radio_station(&conn, &station, position).unwrap();
    assert_eq!(names(), ["A", "B", "C"]);
}
