#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if let Err(err) = e_reader::run() {
        log::error!("{err:#}");
        std::process::exit(1);
    }
}
