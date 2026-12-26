//! A BlueZ that isn't one, for a hidden session (docs/TESTING.md): `pretend_bluez DIR ADDRESS`. Those with the same folder
//! are near each other. A file there called ADDRESS.off, without the colons, turns it off, and one called .on on again.

#[tokio::main]
async fn main() {
    let mut said = std::env::args().skip(1);
    let (Some(dir), Some(address)) = (said.next(), said.next()) else { panic!("pretend_bluez DIR ADDRESS") };
    // Never this computer's own bus, which has its real Bluetooth on it.
    assert!(std::env::var_os("SEIDR_DRIVE").is_some(), "only in a hidden session");
    let it =
        seidr_engine::bluetooth::testing::Pretend::on_system(dir.as_ref(), &address).await.expect("a bus of its own");
    println!("there");
    let mut was = (false, vec![]);
    loop {
        let now = (it.looks(), it.adverts());
        if now != was {
            println!("looks: {}, adverts: {:?}", now.0, now.1);
            was = now;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}
