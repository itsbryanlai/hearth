//! The stdio MCP helper an agent launches: `hearth-mcp --socket <path> --token <t>`.

use std::path::PathBuf;

fn main() {
    let mut socket = None;
    let mut token = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--socket" => socket = args.next().map(PathBuf::from),
            "--token" => token = args.next(),
            _ => {}
        }
    }
    let (Some(socket), Some(token)) = (socket, token) else {
        eprintln!("usage: hearth-mcp --socket <path> --token <token>");
        std::process::exit(2);
    };
    if hearth_mcp_local::run_stdio(&socket, &token).is_err() {
        std::process::exit(1);
    }
}
