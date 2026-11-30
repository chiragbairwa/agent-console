//! The Agent Console core: the logic of the console, with no HTTP.
//! Each module is a port of `src/<name>.ts` and keeps its behaviour.

pub mod version;
pub mod shq;
pub mod slug;
pub mod guard;
pub mod paths;
pub mod store;
pub mod steps;
pub mod chatlist;
pub mod docpath;
pub mod digest;
pub mod dirs;
pub mod repos;
pub mod branches;
pub mod hosts;
pub mod types;
pub mod tmux;
pub mod ssh;
pub mod remotefs;
pub mod hostcheck;
pub mod external;
pub mod agents;
pub mod sessionfiles;
pub mod viewer;
pub mod hostpool;
pub mod workers;
pub mod advisor;
pub mod tools;
pub mod sendtohost;
pub mod doctor;
