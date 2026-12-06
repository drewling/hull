use super::*;
use std::io::{Read, Write};

mod automatic_briefing;
mod away_return;
mod first_run_provider_attach;
mod live_messages;
mod palette_release;
mod seat_plan_keyboard_toggle;
mod welcome_keyboard;

fn read_request(socket: &mut std::net::TcpStream) -> serde_json::Value {
    socket
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .unwrap();
    let mut bytes = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let count = socket.read(&mut buffer).unwrap();
        assert_ne!(count, 0, "provider request ended early");
        bytes.extend_from_slice(&buffer[..count]);
        let request = String::from_utf8_lossy(&bytes);
        if let Some((head, body)) = request.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")?
                        .trim()
                        .parse::<usize>()
                        .ok()
                })
                .unwrap_or(0);
            if body.len() >= length {
                return serde_json::from_str(body).unwrap();
            }
        }
    }
}

fn serve_question(listener: &std::net::TcpListener, release: &std::sync::mpsc::Receiver<()>) {
    let (mut socket, _) = listener.accept().unwrap();
    let request = read_request(&mut socket);
    let name = request["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str())
        .find(|name| name.contains("61736b5f75736572") || name.contains("ask_user"))
        .expect("ask_user tool is registered");
    release
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("release provider");
    let arguments =
        serde_json::json!({"question":"A new live question?","options":["Yes","No"]}).to_string();
    let delta = serde_json::json!({"id":"fixture","object":"chat.completion.chunk","created":0,"model":"fixture","choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call_ask","type":"function","function":{"name":name,"arguments":arguments}}]},"finish_reason":null}]});
    let finish = serde_json::json!({"id":"fixture","object":"chat.completion.chunk","created":0,"model":"fixture","choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]});
    let body = format!("data: {delta}\n\ndata: {finish}\n\ndata: [DONE]\n\n");
    write!(socket, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
}
