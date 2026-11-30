//! The Agent Console core: the logic of the console, with no HTTP.
//! Each module is a port of `src/<name>.ts` and keeps its behaviour.

pub mod advisor;
pub mod agents;
pub mod branches;
pub mod chatlist;
pub mod digest;
pub mod dirs;
pub mod docpath;
pub mod doctor;
pub mod external;
pub mod fakes;
pub mod hook;
pub mod guard;
pub mod hostcheck;
pub mod hostpool;
pub mod hosts;
pub mod paths;
pub mod remotefs;
pub mod repos;
pub mod sendtohost;
pub mod sessionfiles;
pub mod shq;
pub mod slug;
pub mod ssh;
pub mod steps;
pub mod store;
pub mod tmux;
pub mod tools;
pub mod types;
pub mod version;
pub mod viewer;
pub mod workers;
