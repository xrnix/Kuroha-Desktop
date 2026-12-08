use kuroha_sources::http::HttpClient;
use std::collections::HashMap;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let method = args.get(1).map(|s| s.as_str()).unwrap_or("GET");
    let url = args.get(2).expect("url");
    let body = args.get(3).map(|s| s.as_str()).unwrap_or("");
    let http = HttpClient::new(30)?;
    let mut headers = HashMap::new();
    headers.insert("Accept-Language".to_string(), "de-DE,de;q=0.9,en-US;q=0.8,en;q=0.7".to_string());
    headers.insert("X-Requested-With".to_string(), "XMLHttpRequest".to_string());
    if let Ok(t) = std::env::var("TOKEN") {
        headers.insert("Access-Token".to_string(), t);
    }
    let out = if method.eq_ignore_ascii_case("POST") {
        let r = std::env::var("REFERER").unwrap_or_else(|_| "https://mangamillion.shueisha.co.jp/".into());
        http.post_form_text(url, &[], &headers, Some(&r)).await
    } else {
        let r = std::env::var("REFERER").unwrap_or_else(|_| "https://mangamillion.shueisha.co.jp/".into());
        http.get_text(url, &headers, Some(&r)).await
    };
    match out {
        Ok(t) => {
            if let Ok(d) = std::env::var("DUMP") { std::fs::write(d, &t)?; }
            println!("OK len={} preview={:?}", t.len(), t.chars().take(200).collect::<String>());
        }
        Err(e) => println!("ERR {e:?}"),
    }
    let _ = body;
    Ok(())
}
