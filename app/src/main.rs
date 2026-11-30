//! Arka: copies of databases and files to this Mac.

// Release builds on Windows are GUI programs: no console window behind Arka (closing it would
// close the app). The log goes to `%LOCALAPPDATA%\Arka\logs`. Debug builds keep the console.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    arka_app::run();
}
