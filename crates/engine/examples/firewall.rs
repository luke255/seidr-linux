//! What Seiðr makes of this computer's firewall, and with `allow`, lets other devices in through it, for good.
//! For a container or a virtual machine with a real firewalld in it: `docs/TESTING.md`.

use seidr_engine::firewall::Firewall;

#[tokio::main]
async fn main() {
    let found = Firewall::look(None).await;
    println!("{found:?}\n{:?}", found.steps(found.kind));
    if std::env::args().any(|a| a == "allow") {
        println!("{:?}", found.allow().await);
    }
}
