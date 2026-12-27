// Stand-in for the Bitwarden CLI, with fixed test data only. It keeps its state in the folder that
// FAKE_BW names: `session` is the one valid session key, `signed-out` is there when signed out, and
// `desktop` when the desktop app can unlock it.
use std::{env, fs, io::Write, path::PathBuf, process::exit};

fn fail(message: &str) -> ! {
    // As the real one does when Node.js is newer than it expects.
    eprintln!("(node:1) [DEP0040] DeprecationWarning: The `punycode` module is deprecated.");
    eprintln!("{message}");
    exit(1);
}

fn main() {
    let dir = PathBuf::from(env::var_os("FAKE_BW").expect("FAKE_BW"));
    let args: Vec<String> = env::args().skip(1).collect();
    let mut log = fs::File::options().create(true).append(true).open(dir.join("log")).unwrap();
    writeln!(log, "{}", args.join(" ")).unwrap();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    if a == ["unlock", "--raw"] {
        if dir.join("desktop").exists() {
            println!("Unlocking with biometrics...");
            print!("{}", new_session(&dir));
        } else {
            // Asks, and waits for an answer that never comes.
            eprint!("? Master password: [input is hidden] ");
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
        return;
    }
    let ["--nointeraction", a @ ..] = a.as_slice() else { fail("asked something") };

    let valid = fs::read_to_string(dir.join("session")).ok();
    let status = if dir.join("signed-out").exists() {
        "unauthenticated"
    } else if valid.is_some() && env::var("BW_SESSION").ok() == valid {
        "unlocked"
    } else {
        "locked"
    };
    match (a, status) {
        (["status"], _) => print!(r#"{{"serverUrl":null,"status":"{status}"}}"#),
        (_, "unauthenticated") => fail("You are not logged in."),
        (["unlock", "--raw", "--passwordenv", variable], _) => {
            if env::var(variable).ok().as_deref() != Some("master") {
                fail("Invalid master password.");
            }
            // Slow enough for a second session to want it too.
            std::thread::sleep(std::time::Duration::from_millis(300));
            print!("{}", new_session(&dir));
        }
        (_, "locked") => fail("Vault is locked."),
        (["sync"], _) => print!("Syncing complete."),
        (["list", "items"], _) => print!("[{},{},{}]", login(), key(&dir), r#"{"id":"n-1","type":2,"name":"Test note"}"#),
        (["get", "item", "0b1c-login"], _) => print!("{}", login()),
        (["get", "item", "0b1c-key"], _) => print!("{}", key(&dir)),
        (["get", "item", "0b1c-trash"], _) => print!("{}", login().replace(r#""type":1"#, r#""type":1,"deletedDate":"2026-12-01T00:00:00.000Z""#)),
        (["get", "item", _], _) => fail("Not found."),
        (other, _) => fail(&format!("unexpected arguments: {other:?}")),
    }
}

fn new_session(dir: &std::path::Path) -> String {
    let key = format!("key{}==", std::process::id());
    fs::write(dir.join("session"), &key).unwrap();
    key
}

fn login() -> String {
    r#"{"id":"0b1c-login","type":1,"name":"Test box","login":{"username":"user","password":"pass","totp":null}}"#.into()
}

/// The test servers write the key when they start.
fn key(dir: &std::path::Path) -> String {
    let pem = fs::read_to_string(dir.join("key")).unwrap().replace('\n', "\\n");
    format!(r#"{{"id":"0b1c-key","type":5,"name":"Test key","login":null,"sshKey":{{"privateKey":"{pem}","publicKey":"","keyFingerprint":""}}}}"#)
}
