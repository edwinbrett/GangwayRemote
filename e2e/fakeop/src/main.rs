// Stand-in for the 1Password CLI, with fixed test data only.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        ["vault", "list", "--format", "json"] => print!(r#"[{{"id":"v1","name":"Servers"}}]"#),
        ["item", "list", "--vault", "v1", "--format", "json"] => {
            print!(r#"[{{"id":"i1","title":"Test box","category":"LOGIN"}}]"#)
        }
        ["item", "get", "i1", "--vault", "v1", "--format", "json"] => print!(
            r#"{{"id":"i1","fields":[{{"id":"username","type":"STRING","purpose":"USERNAME","label":"username","value":"user","reference":"op://Servers/Test box/username"}},{{"id":"password","type":"CONCEALED","purpose":"PASSWORD","label":"password","value":"pass","reference":"op://Servers/Test box/password"}}]}}"#
        ),
        ["read", "--no-newline", "op://Servers/Test box/username"] => print!("user"),
        ["read", "--no-newline", "op://Servers/Test box/password"] => print!("pass"),
        ["read", "--no-newline", "op://Servers/Team/password"] => {
            print!("another staple entirely")
        }
        other => {
            eprintln!("[ERROR] unexpected arguments: {other:?}");
            std::process::exit(1);
        }
    }
}
