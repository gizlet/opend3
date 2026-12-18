//! Standalone headless LAN authoritative server for `opend3` (zero GPU/SDL2 dependencies).
//! Full networking and multiplayer rift loop land in M3.

use std::env;
use std::process;

use opend3_formats::casc::CascArchive;
use opend3_net::{DEFAULT_DISCOVERY_PORT, DEFAULT_GAME_PORT, MAX_PLAYERS, PROTOCOL_VERSION};
use opend3_pack::PackRuntime;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut data_dir: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--data" => {
                i += 1;
                data_dir = args.get(i).cloned();
            }
            "--help" | "-h" => {
                eprintln!(
                    "opend3-server (proto v{PROTOCOL_VERSION}, max {MAX_PLAYERS} players)\n\
                     Usage: opend3-server --data <dir> [--port {DEFAULT_GAME_PORT}] [--discovery-port {DEFAULT_DISCOVERY_PORT}]"
                );
                return;
            }
            _ => {}
        }
        i += 1;
    }

    println!(
        "opend3-server ready (proto v{PROTOCOL_VERSION}, tcp={DEFAULT_GAME_PORT}, udp_discovery={DEFAULT_DISCOVERY_PORT}, max_players={MAX_PLAYERS})"
    );
    if let Some(dir) = data_dir {
        match PackRuntime::try_open(&dir) {
            Ok(Some(pack)) => {
                let m = &pack.manifest;
                println!(
                    "Loaded packed data {}: v{} ({}/{}) source={} {} areas={} (LAN transport arrives in M3)",
                    dir,
                    m.version,
                    m.mode,
                    m.profile,
                    m.source_branch,
                    m.source_version,
                    m.areas.join(",")
                );
            }
            Ok(None) => match CascArchive::open(&dir, None) {
                Ok(arc) => {
                    let s = arc.summary();
                    println!(
                        "Loaded data {}: version={} branch={} toc={} (LAN transport arrives in M3)",
                        dir, s.build.version, s.build.branch, s.toc_entries
                    );
                }
                Err(e) => {
                    eprintln!("Failed to open {dir}: {e}");
                    process::exit(1);
                }
            },
            Err(e) => {
                eprintln!("Failed to open packed data at {dir}: {e}");
                process::exit(1);
            }
        }
    } else {
        println!(
            "Pass --data <dir> to verify headless archive loading (LAN transport arrives in M3)."
        );
    }
}
