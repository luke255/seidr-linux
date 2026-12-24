use std::fmt;

/// A password, token or key. Prints as nothing, so it can't reach a log by way of `{:?}`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: impl Into<String>) -> Secret {
        Secret(s.into())
    }

    /// The secret itself: only for what sends or stores it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(…)")
    }
}

/// Everything needed to talk to a server as somebody (Android's `ServerConfig`).
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Login {
    pub url: String,
    /// As it was typed, which signs in just the same; the server may spell it another way.
    pub username: String,
    pub password: Secret,
    /// A kid's or the guest account: the grown-up whose lists it goes by.
    pub kid_of: Option<String>,
    /// The shared guest account: a kid's rules, and read-only too.
    pub guest: bool,
}

impl Login {
    pub fn new(url: impl Into<String>, username: impl Into<String>, password: impl Into<String>) -> Login {
        let (url, username) = (url.into(), username.into());
        Login { url, username, password: Secret::new(password), kid_of: None, guest: false }
    }

    pub fn is_kid(&self) -> bool {
        self.kid_of.is_some()
    }

    /// A kid's or the guest account: sees only what a grown-up's lists allow.
    pub fn is_limited(&self) -> bool {
        self.is_kid() || self.guest
    }
}

/// Nothing at all: the address and username are private too.
impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Login(…)")
    }
}

/// Who an account is to everything kept for it: the same person on the same server, whatever address it's
/// reached at. The pool is the server (`main` for the first), whose downloads its accounts share.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct AccountId {
    pool: String,
    user: String,
}

impl AccountId {
    pub fn new(pool: &str, username: &str) -> AccountId {
        AccountId { pool: pool.to_owned(), user: username.trim().to_lowercase() }
    }

    pub fn pool(&self) -> &str {
        &self.pool
    }

    /// As database rows name it.
    pub fn id(&self) -> String {
        format!("{}|{}", self.pool, self.user)
    }

    /// The same as a file name.
    pub fn key(&self) -> String {
        super::md5(&self.id())
    }
}

impl fmt::Debug for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccountId(…)")
    }
}

/// Usernames are never compared exactly: servers take them in any case, and spell them their own way.
pub fn same_user(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_about_a_login_is_printed() {
        let mut login = Login::new("https://music.example", "alice", "hunter2");
        login.kid_of = Some("bob".into());
        let id = AccountId::new("main", "alice");
        let out = format!("{login:?} {:?} {id:?}", login.password);
        for secret in ["music.example", "alice", "hunter2", "bob"] {
            assert!(!out.contains(secret), "{out}");
        }
    }

    #[test]
    fn an_account_is_the_same_however_the_name_is_typed() {
        assert_eq!(AccountId::new("main", " Björn ").id(), "main|björn");
        assert_eq!(AccountId::new("main", "BJÖRN").key(), AccountId::new("main", "björn").key());
        assert_ne!(AccountId::new("s2", "björn").key(), AccountId::new("main", "björn").key());
        // md5("main|alice"), so a folder is named as Android names it.
        assert_eq!(AccountId::new("main", "alice").key(), super::super::md5("main|alice"));
        assert!(same_user("LUKE ", "luke") && !same_user("luke", "lukas"));
    }
}
