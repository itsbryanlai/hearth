//! The stdio MCP helper an agent launches: `hearth-mcp --socket <path>`, with the
//! session token in `HEARTH_MCP_TOKEN` (never on the command line).

use std::path::PathBuf;

fn main() {
    let mut socket = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--socket" {
            socket = args.next().map(PathBuf::from);
        }
    }
    let token = hearth_mcp_local::take_token();
    let (Some(socket), Some(token)) = (socket, token) else {
        eprintln!("usage: HEARTH_MCP_TOKEN=<token> hearth-mcp --socket <path>");
        std::process::exit(2);
    };
    if hearth_mcp_local::run_stdio(&socket, &token).is_err() {
        std::process::exit(1);
    }
}
