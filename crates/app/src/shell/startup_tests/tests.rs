use super::*;
use crate::runtime_data::test_support::read_provider_request as read_request;
use std::io::Write;

mod away_return;
mod first_run_provider_attach;
mod live_messages;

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
