//! Whether the server can be reached. A network isn't enough: a laptop away from home without its VPN has one, and no
//! server. So it takes both: what the system says of the network, and what the last request saw.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub network: bool,
    pub reachable: bool,
    /// The network costs money by the byte.
    pub metered: bool,
    /// How many times it's come back within reach: what failed before then is worth another try.
    pub returns: u32,
}

/// Both start as true: nothing's greyed out until something has failed.
impl Default for Status {
    fn default() -> Status {
        Status { network: true, reachable: true, metered: false, returns: 0 }
    }
}

impl Status {
    /// Songs that aren't downloaded can be played.
    pub fn online(&self) -> bool {
        self.network && self.reachable
    }

    pub fn set_network(&mut self, there: bool) {
        let was = self.online();
        self.network = there;
        self.came_back(was);
    }

    pub fn set_reachable(&mut self, reachable: bool) {
        let was = self.online();
        self.reachable = reachable;
        self.came_back(was);
    }

    fn came_back(&mut self, was: bool) {
        if !was && self.online() {
            self.returns = self.returns.wrapping_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Android's ServerStatusTest.
    #[test]
    fn counts_each_time_the_server_comes_back_and_nothing_else() {
        let mut s = Status::default();
        assert!(s.online());
        s.set_reachable(true);
        assert_eq!(s.returns, 0);
        s.set_reachable(false);
        s.set_network(false);
        assert_eq!(s.returns, 0);
        s.set_network(true);
        assert_eq!(s.returns, 0, "a network, but no server yet");
        s.set_reachable(true);
        assert_eq!(s.returns, 1);
        s.set_network(false);
        s.set_network(true);
        assert_eq!(s.returns, 2);
    }
}
