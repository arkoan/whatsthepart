// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Lancée par Claude Desktop avec `--mcp` : connecteur sur l'entrée/sortie standard, sans fenêtre.
    if std::env::args().skip(1).any(|a| a == "--mcp") {
        choral_reader_lib::mcp_stdio::run();
        return;
    }
    choral_reader_lib::run()
}
