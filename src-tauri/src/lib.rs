pub mod clients;
mod desktop;
pub mod engine;
pub mod model;
pub mod network;
mod self_check;
pub mod startup;
pub mod storage;

#[cfg(test)]
mod tests;

pub fn run() {
    desktop::run();
}
