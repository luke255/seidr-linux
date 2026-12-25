//! The list in the database. It has no passwords, so it's there whatever the keyring says.

use std::collections::{BTreeMap, BTreeSet};

use rusqlite::{Connection, OptionalExtension, Row, params};
use seidr_core::accounts::Account;
use seidr_core::server::AccountId;

use crate::db::Db;

const IN_USE: &str = "account_in_use";
const MACHINE: &str = "machine";

#[derive(Clone)]
pub(super) struct List(pub Db);

type Done<T> = rusqlite::Result<T>;

fn account(r: &Row) -> Done<Account> {
    let username: String = r.get("username")?;
    Ok(Account {
        id: AccountId::new(&r.get::<_, String>("pool")?, &username),
        url: r.get("url")?,
        username,
        kid_of: r.get("kid_of")?,
        guest: r.get("guest")?,
        locked: r.get("locked")?,
        last_used: r.get("last_used")?,
        spelling: r.get("spelling")?,
    })
}

fn set_device(c: &Connection, key: &str, value: &str) -> Done<()> {
    c.execute("INSERT OR REPLACE INTO pref VALUES ('device', ?, ?)", params![key, value]).map(drop)
}

fn device(c: &Connection, key: &str) -> Done<Option<String>> {
    c.query_row("SELECT value FROM pref WHERE store = 'device' AND key = ?", [key], |r| r.get(0)).optional()
}

impl List {
    pub fn all(&self) -> Done<Vec<Account>> {
        self.0.with(|c| c.prepare("SELECT * FROM account ORDER BY place")?.query_map([], account)?.collect())
    }

    /// The id of whoever was in use last.
    pub fn in_use(&self) -> Done<Option<String>> {
        self.0.with(|c| device(c, IN_USE))
    }

    pub fn set_in_use(&self, who: Option<&AccountId>) -> Done<()> {
        self.0.with(|c| match who {
            Some(id) => set_device(c, IN_USE, &id.id()),
            None => c.execute("DELETE FROM pref WHERE store = 'device' AND key = ?", [IN_USE]).map(drop),
        })
    }

    /// In its place if it's there, else at the end.
    pub fn save(&self, a: &Account) -> Done<()> {
        let sql = "INSERT INTO account (id, pool, url, username, kid_of, guest, locked, last_used, spelling)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) ON CONFLICT (id) DO UPDATE SET url = excluded.url,
            username = excluded.username, kid_of = excluded.kid_of, guest = excluded.guest, locked = excluded.locked,
            last_used = excluded.last_used, spelling = excluded.spelling";
        let row =
            params![a.id.id(), a.id.pool(), a.url, a.username, a.kid_of, a.guest, a.locked, a.last_used, a.spelling];
        self.0.with(|c| {
            // They're back before their downloads have gone, and may keep them.
            c.execute("DELETE FROM signed_out WHERE owner = ?", [a.id.id()])?;
            c.execute(sql, row).map(drop)
        })
    }

    /// All of them at once, and nobody's in use if it was one of them. What's theirs alone in the database goes too.
    pub fn remove(&self, going: &[Account]) -> Done<()> {
        self.0.with(|c| {
            let tx = c.transaction()?;
            for id in going.iter().map(|a| a.id.id()) {
                tx.execute("DELETE FROM account WHERE id = ?", [&id])?;
                // Their downloads take longer, and must go even if Seiðr's stopped first.
                tx.execute("INSERT OR IGNORE INTO signed_out VALUES (?)", [&id])?;
                tx.execute("DELETE FROM pref WHERE store = 'device' AND key = ? AND value = ?", [IN_USE, &id])?;
                tx.execute("DELETE FROM playlist_play WHERE user = ?", [&id])?;
                // Not LIKE: a name can have a % in it.
                tx.execute("DELETE FROM pref WHERE substr(key, -length(?1)) = ?1", [format!(":{id}")])?;
            }
            tx.commit()
        })
    }

    pub fn addresses(&self) -> Done<BTreeMap<String, String>> {
        self.0.with(|c| {
            c.prepare("SELECT url, pool FROM server_address")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
        })
    }

    pub fn know(&self, url_key: &str, pool: &str) -> Done<()> {
        self.0.with(|c| c.execute("INSERT OR REPLACE INTO server_address VALUES (?, ?)", [url_key, pool]).map(drop))
    }

    /// Every pool there's ever been here. One with downloads counts whatever's happened to its address, or another server
    /// would be taken for it, and its songs for that one's.
    pub fn pools(&self) -> Done<BTreeSet<String>> {
        let sql = "SELECT pool FROM server_address UNION SELECT pool FROM account UNION SELECT pool FROM download
            UNION SELECT pool FROM offline_source";
        self.0.with(|c| c.prepare(sql)?.query_map([], |r| r.get(0))?.collect())
    }

    /// Somebody copied Seiðr's folder to another computer, `machine`: what's about the old one is dropped, so the two
    /// are never the same device, and this one starts signed out with the server and name filled in. True if so.
    pub fn is_elsewhere(&self, machine: &str) -> Done<bool> {
        self.0.with(|c| {
            let tx = c.transaction()?;
            let was = device(&tx, MACHINE)?;
            let elsewhere = was.as_ref().is_some_and(|was| was != machine);
            if elsewhere {
                // Whatever else is about the computer goes here as well: Connect's key (job C1). Downloads stay: whoever
                // signs in to that server again has them (`pools`).
                tx.execute_batch(
                    "DELETE FROM pref WHERE store = 'device'; DELETE FROM account; DELETE FROM server_address;",
                )?;
            }
            if was.as_deref() != Some(machine) {
                set_device(&tx, MACHINE, machine)?;
            }
            tx.commit()?;
            Ok(elsewhere)
        })
    }
}
