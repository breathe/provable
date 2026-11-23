//! Where processes are not yet followed out of their group (everywhere but macOS): the
//! process group is the unit. On Linux, cgroup v2 is the planned way to follow them.

use crate::Containment;
use std::io;
use std::time::Duration;

pub const CONTAINMENT: Containment = Containment::Group;

pub struct Follower;

impl Follower {
    pub fn new() -> io::Result<Follower> {
        Ok(Follower)
    }

    pub fn watch(&mut self, _pid: i32) {}

    pub fn wait(&mut self, timeout: Duration) {
        std::thread::sleep(timeout);
    }

    pub fn live(&self) -> Vec<i32> {
        vec![]
    }
}

pub fn name(_pid: i32) -> String {
    String::new()
}
