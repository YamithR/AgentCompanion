// Sin consola en release (app de bandeja).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    agentcompanion_lib::run();
}
