//! `psvr2-ctl` — CLI client for our custom `psvr2-triggersd` REST API.

use std::env;
use std::io::{Read, Write};
use std::net::TcpStream;

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 || matches!(args[1].as_str(), "-h" | "--help" | "help") {
        print_help();
        return;
    }

    let host = env::var("PSVR2_API_ADDR").unwrap_or_else(|_| "127.0.0.1:8765".to_string());

    let (method, path, body) = match args[1].as_str() {
        "status" => ("GET", "/api/v1/status".to_string(), None),
        "reset" => ("POST", "/api/v1/reset".to_string(), Some("{}".to_string())),
        "rescan" => ("POST", "/api/v1/rescan".to_string(), Some("{}".to_string())),
        "init" => {
            let hand = args.get(2).map(|s| s.as_str()).unwrap_or("both");
            ("POST", "/api/v1/init".to_string(), Some(format!(r#"{{"hand":"{hand}"}}"#)))
        }
        "probe" => {
            let hand = args.get(2).map(|s| s.as_str()).unwrap_or("both");
            ("POST", "/api/v1/probe".to_string(), Some(format!(r#"{{"hand":"{hand}"}}"#)))
        }
        "preset" => {
            let name = args.get(2).unwrap_or_else(|| usage_exit("preset <name> [left|right|both]"));
            let hand = args.get(3).map(|s| s.as_str()).unwrap_or("both");
            ("POST", format!("/api/v1/presets/{name}"), Some(format!(r#"{{"hand":"{hand}"}}"#)))
        }
        "weapon" => {
            let hand = args.get(2).unwrap_or_else(|| usage_exit("weapon <left|right|both> <start 2-7> <end 3-8> <strength 1-8>"));
            let start: u8 = parse_arg(&args, 3, 2);
            let end: u8 = parse_arg(&args, 4, 6);
            let strength: u8 = parse_arg(&args, 5, 8);
            (
                "POST",
                format!("/api/v1/triggers/{hand}"),
                Some(format!(
                    r#"{{"mode":"weapon","start_position":{start},"end_position":{end},"strength":{strength}}}"#
                )),
            )
        }
        "feedback" => {
            let hand = args.get(2).unwrap_or_else(|| usage_exit("feedback <left|right|both> <pos 0-9> <strength 1-8>"));
            let pos: u8 = parse_arg(&args, 3, 2);
            let strength: u8 = parse_arg(&args, 4, 6);
            (
                "POST",
                format!("/api/v1/triggers/{hand}"),
                Some(format!(r#"{{"mode":"feedback","position":{pos},"strength":{strength}}}"#)),
            )
        }
        "vibration" => {
            let hand = args.get(2).unwrap_or_else(|| usage_exit("vibration <left|right|both> <pos 0-9> <amp 1-8> <freq 1-255>"));
            let pos: u8 = parse_arg(&args, 3, 2);
            let amp: u8 = parse_arg(&args, 4, 6);
            let freq: u8 = parse_arg(&args, 5, 30);
            (
                "POST",
                format!("/api/v1/triggers/{hand}"),
                Some(format!(
                    r#"{{"mode":"vibration","position":{pos},"amplitude":{amp},"frequency":{freq}}}"#
                )),
            )
        }
        "bow" => {
            let hand = args.get(2).unwrap_or_else(|| usage_exit("bow <left|right|both> <start> <end> <strength> <snap>"));
            let start: u8 = parse_arg(&args, 3, 1);
            let end: u8 = parse_arg(&args, 4, 6);
            let strength: u8 = parse_arg(&args, 5, 6);
            let snap: u8 = parse_arg(&args, 6, 6);
            (
                "POST",
                format!("/api/v1/triggers/{hand}"),
                Some(format!(
                    r#"{{"mode":"bow","start_position":{start},"end_position":{end},"strength":{strength},"snap_force":{snap}}}"#
                )),
            )
        }
        "raw-json" => {
            let hand = args.get(2).unwrap_or_else(|| usage_exit("raw-json <left|right|both> '<json>'"));
            let json = args.get(3).unwrap_or_else(|| usage_exit("raw-json <left|right|both> '<json>'"));
            ("POST", format!("/api/v1/triggers/{hand}"), Some(json.clone()))
        }
        other => {
            eprintln!("Unknown command: {other}");
            print_help();
            std::process::exit(2);
        }
    };

    match send_http(&host, method, &path, body.as_deref()) {
        Ok(resp) => println!("{resp}"),
        Err(e) => {
            eprintln!("Failed to contact psvr2-triggersd at {host}: {e}");
            std::process::exit(1);
        }
    }
}

fn parse_arg(args: &[String], idx: usize, default: u8) -> u8 {
    args.get(idx)
        .and_then(|s| s.parse::<u8>().ok())
        .unwrap_or(default)
}

fn usage_exit(usage: &str) -> ! {
    eprintln!("Usage: psvr2-ctl {usage}");
    std::process::exit(2);
}

fn send_http(host: &str, method: &str, path: &str, body: Option<&str>) -> std::io::Result<String> {
    let mut stream = TcpStream::connect(host)?;
    let payload = body.unwrap_or("");
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    stream.write_all(req.as_bytes())?;
    let mut raw = String::new();
    stream.read_to_string(&mut raw)?;
    if let Some((_, b)) = raw.split_once("\r\n\r\n") {
        Ok(b.to_string())
    } else {
        Ok(raw)
    }
}

fn print_help() {
    println!(
        "psvr2-ctl — CLI client for psvr2-triggersd (override addr via PSVR2_API_ADDR=127.0.0.1:8765)\n\n\
         COMMANDS:\n\
           status                                          Show controller & live MCU status\n\
           reset                                           Reset both triggers to Off (0x05)\n\
           rescan                                          Rescan /dev/hidraw* Bluetooth devices\n\
           init [left|right|both]                          Send 64B Feature Report 0x05 handshake\n\
           probe [left|right|both]                         Read live MCU trigger state & battery\n\
           preset <name> [left|right|both]                 Apply preset (pistol, shotgun, rifle_auto, bow, chainsaw, heavy_resistance, soft_wall, off)\n\
           weapon <hand> [start] [end] [strength]          Set Weapon click effect (0x25)\n\
           feedback <hand> [position] [strength]           Set Feedback resistance (0x21)\n\
           vibration <hand> [pos] [amp] [freq_hz]          Set Vibration effect (0x26)\n\
           bow <hand> [start] [end] [strength] [snap]      Set Bow effect (0x22)\n\
           raw-json <hand> '<json>'                        Send arbitrary JSON effect"
    );
}
