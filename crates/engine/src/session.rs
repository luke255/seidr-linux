//! Whose music this is: who's signed in, or whoever another device is playing for here.

use seidr_core::address;
use seidr_core::server::{AccountId, Login};

/// A login, and what it is to this device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    pub login: Login,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// One of this device's accounts: what it sees is kept.
    Account(AccountId),
    /// Came with the music another device sent (Connect). In memory only, and never used for Navidrome's own API.
    Visitor,
    /// Being tried before it's kept.
    Trying,
}

impl Who {
    pub fn account(id: AccountId, login: Login) -> Who {
        Who { login, kind: Kind::Account(id) }
    }

    pub fn visitor(login: Login) -> Who {
        Who { login, kind: Kind::Visitor }
    }

    pub fn trying(login: Login) -> Who {
        Who { login, kind: Kind::Trying }
    }

    pub fn id(&self) -> Option<&AccountId> {
        if let Kind::Account(id) = &self.kind { Some(id) } else { None }
    }

    /// The server's on this computer.
    pub(crate) fn is_here(&self) -> bool {
        url::Url::parse(&self.login.url).is_ok_and(|u| u.host_str().is_some_and(address::is_this_computer))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InUse {
    pub account: Option<Who>,
    pub visitor: Option<Who>,
}

impl InUse {
    /// Whose music plays: the account in use, else the visitor.
    pub fn now(&self) -> Option<&Who> {
        self.account.as_ref().or(self.visitor.as_ref())
    }
}
