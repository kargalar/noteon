use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use crate::config;
use crate::error::{Error, Result};

use super::runner::{self, RunEvent, RunRequest};
use super::tools::{ToolHost, definitions};
use super::{DEFAULT_API_BASE_URL, DEFAULT_API_MODEL};

const MAX_TOOL_ROUNDS: usize = 24;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

pub(super) fn run(
    request: &RunRequest,
    sender: &Sender<RunEvent>,
    cancellation: &AtomicBool,
) -> Result<()> {
    let repaint = || {
        if let Some(context) = &request.context {
            context.request_repaint();
        }
    };
    let snapshot = runner::create_snapshot(&request.data_directory)?;
    let _ = sender.send(RunEvent::SnapshotReady(snapshot));
    repaint();

    if cancellation.load(Ordering::Acquire) {
        return Err(Error::Invalid("Assistant stopped.".into()));
    }

    let endpoint = chat_completions_endpoint(&request.api_base_url)?;
    let api_key = request.api_key.trim();
    if api_key.is_empty() && endpoint.to_ascii_lowercase().contains("api.openai.com") {
        return Err(Error::Invalid(
            "OpenAI API key is missing. Add your API key in Assistant settings (⚙).".into(),
        ));
    }

    let model = if request.model.trim().is_empty() {
        DEFAULT_API_MODEL
    } else {
        request.model.trim()
    };

    let database = request.data_directory.join(config::DATABASE_FILE);
    let mut tool_host = ToolHost::open(&database)?;
    let tools = openai_tools();
    let mut messages = build_initial_messages(request);

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(REQUEST_TIMEOUT))
        .http_status_as_error(false)
        .build()
        .into();

    for _ in 0..MAX_TOOL_ROUNDS {
        if cancellation.load(Ordering::Acquire) {
            return Err(Error::Invalid("Assistant stopped.".into()));
        }
        let _ = sender.send(RunEvent::Thinking);
        repaint();

        let payload = json!({
            "model": model,
            "messages": messages,
            "tools": tools,
            "tool_choice": "auto",
        });

        let response_json = post_chat_completion(&agent, &endpoint, api_key, &payload)?;
        if cancellation.load(Ordering::Acquire) {
            return Err(Error::Invalid("Assistant stopped.".into()));
        }

        let message = response_json
            .pointer("/choices/0/message")
            .ok_or_else(|| Error::Invalid("OpenAI API returned no assistant message.".into()))?;

        let text = extract_message_text(message);
        let tool_calls = message
            .get("tool_calls")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        if tool_calls.is_empty() {
            if let Some(reply) = text {
                let _ = sender.send(RunEvent::Message(reply));
                repaint();
            }
            return Ok(());
        }

        if let Some(interim) = text.as_ref() {
            let _ = sender.send(RunEvent::Message(interim.clone()));
            repaint();
        }

        messages.push(json!({
            "role": "assistant",
            "content": text,
            "tool_calls": tool_calls,
        }));

        let mut viewed_images: Vec<Vec<u8>> = Vec::new();
        for tool_call in &tool_calls {
            if cancellation.load(Ordering::Acquire) {
                return Err(Error::Invalid("Assistant stopped.".into()));
            }
            let call_id = tool_call
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("call");
            let name = tool_call
                .pointer("/function/name")
                .and_then(Value::as_str)
                .unwrap_or("");
            let args = parse_tool_arguments(tool_call.pointer("/function/arguments"));

            if !name.is_empty() {
                let _ = sender.send(RunEvent::ToolCall(name.to_owned()));
                repaint();
            }

            let content = if name == "view_page_image" {
                match tool_host.view_page_image(&args) {
                    Ok((metadata, jpeg)) => {
                        viewed_images.push(jpeg);
                        metadata.to_string()
                    }
                    Err(error) => json!({ "error": error.to_string() }).to_string(),
                }
            } else {
                match tool_host.call(name, &args) {
                    Ok(value) => value.to_string(),
                    Err(error) => json!({ "error": error.to_string() }).to_string(),
                }
            };

            messages.push(json!({
                "role": "tool",
                "tool_call_id": call_id,
                "content": content,
            }));
        }

        if !viewed_images.is_empty() {
            let mut parts = vec![json!({
                "type": "text",
                "text": "Here is the image returned by view_page_image.",
            })];
            for jpeg in viewed_images {
                parts.push(image_url_part(&jpeg));
            }
            messages.push(json!({
                "role": "user",
                "content": parts,
            }));
        }
    }

    Err(Error::Invalid(
        "The assistant reached the maximum number of tool steps.".into(),
    ))
}

fn chat_completions_endpoint(raw_base_url: &str) -> Result<String> {
    let trimmed = raw_base_url.trim().trim_end_matches('/');
    let base = if trimmed.is_empty() {
        DEFAULT_API_BASE_URL
    } else {
        trimmed
    };
    if !base.starts_with("http://") && !base.starts_with("https://") {
        return Err(Error::Invalid(
            "API Base URL must start with http:// or https://.".into(),
        ));
    }
    if base.ends_with("/chat/completions") {
        Ok(base.to_owned())
    } else {
        Ok(format!("{base}/chat/completions"))
    }
}

fn openai_tools() -> Vec<Value> {
    definitions()
        .into_iter()
        .map(|tool| {
            json!({
                "type": "function",
                "function": {
                    "name": tool["name"],
                    "description": tool["description"],
                    "parameters": tool["inputSchema"],
                }
            })
        })
        .collect()
}

fn build_initial_messages(request: &RunRequest) -> Vec<Value> {
    let mut messages = Vec::new();
    if !request.system_prompt.trim().is_empty() {
        messages.push(json!({
            "role": "system",
            "content": request.system_prompt,
        }));
    }
    for turn in &request.history {
        messages.push(json!({
            "role": turn.role,
            "content": turn.text,
        }));
    }
    let user_text = if request.user_message.is_empty() {
        &request.prompt
    } else {
        &request.user_message
    };
    if request.images.is_empty() {
        messages.push(json!({
            "role": "user",
            "content": user_text,
        }));
    } else {
        let mut parts = vec![json!({
            "type": "text",
            "text": user_text,
        })];
        for jpeg in &request.images {
            parts.push(image_url_part(jpeg));
        }
        messages.push(json!({
            "role": "user",
            "content": parts,
        }));
    }
    messages
}

fn image_url_part(jpeg: &[u8]) -> Value {
    json!({
        "type": "image_url",
        "image_url": {
            "url": format!("data:image/jpeg;base64,{}", STANDARD.encode(jpeg)),
        }
    })
}

fn post_chat_completion(
    agent: &ureq::Agent,
    endpoint: &str,
    api_key: &str,
    payload: &Value,
) -> Result<Value> {
    let mut request = agent
        .post(endpoint)
        .header("Content-Type", "application/json");
    if !api_key.is_empty() {
        request = request.header("Authorization", &format!("Bearer {api_key}"));
    }
    let mut response = request
        .send_json(payload)
        .map_err(|error| Error::Invalid(format!("OpenAI API request failed: {error}")))?;
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|error| Error::Invalid(format!("Could not read OpenAI API response: {error}")))?;
    if !(200..300).contains(&status) {
        return Err(Error::Invalid(format_api_error(status, &body)));
    }
    serde_json::from_str(&body)
        .map_err(|error| Error::Invalid(format!("Invalid OpenAI API JSON response: {error}")))
}

fn format_api_error(status: u16, body: &str) -> String {
    if let Ok(parsed) = serde_json::from_str::<Value>(body)
        && let Some(message) = parsed
            .pointer("/error/message")
            .or_else(|| parsed.get("message"))
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
    {
        return format!("API error ({status}): {message}");
    }
    let snippet = body.trim();
    if snippet.is_empty() {
        format!("API error (HTTP {status}).")
    } else {
        let truncated: String = snippet.chars().take(240).collect();
        format!("API error ({status}): {truncated}")
    }
}

fn extract_message_text(message: &Value) -> Option<String> {
    let content = message.get("content")?;
    if let Some(text) = content.as_str() {
        let trimmed = text.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_owned());
    }
    if let Some(parts) = content.as_array() {
        let combined: Vec<&str> = parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect();
        let joined = combined.join("");
        let trimmed = joined.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_owned());
    }
    None
}

fn parse_tool_arguments(raw: Option<&Value>) -> Value {
    match raw {
        Some(Value::String(text)) => serde_json::from_str(text).unwrap_or_else(|_| json!({})),
        Some(Value::Object(map)) => Value::Object(map.clone()),
        _ => json!({}),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, TcpListener};
    use std::sync::mpsc;

    use super::*;
    use crate::assistant::AssistantProvider;
    use crate::storage::Repository;

    fn read_http_request(stream: &mut std::net::TcpStream) -> String {
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 4096];
        let mut header_end = None;
        let mut content_length = None;
        let mut chunked = false;
        loop {
            let count = stream.read(&mut chunk).unwrap();
            if count == 0 {
                break;
            }
            buffer.extend_from_slice(&chunk[..count]);
            if header_end.is_none()
                && let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n")
            {
                header_end = Some(pos + 4);
                let headers = String::from_utf8_lossy(&buffer[..pos]);
                for line in headers.lines() {
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("content-length") {
                            content_length = value.trim().parse::<usize>().ok();
                        } else if name.eq_ignore_ascii_case("transfer-encoding")
                            && value.to_ascii_lowercase().contains("chunked")
                        {
                            chunked = true;
                        }
                    }
                }
            }
            if let Some(end) = header_end {
                if chunked {
                    if buffer[end..].windows(5).any(|w| w == b"0\r\n\r\n") {
                        break;
                    }
                } else if buffer.len() >= end + content_length.unwrap_or(0) {
                    break;
                }
            }
        }
        let end = header_end.unwrap_or(buffer.len());
        let headers = String::from_utf8_lossy(&buffer[..end]).into_owned();
        if !chunked {
            return format!("{headers}{}", String::from_utf8_lossy(&buffer[end..]));
        }
        let mut decoded = Vec::new();
        let mut rest = &buffer[end..];
        while let Some(pos) = rest.windows(2).position(|w| w == b"\r\n") {
            let size_str = String::from_utf8_lossy(&rest[..pos]);
            let size = usize::from_str_radix(size_str.trim(), 16).unwrap_or(0);
            rest = &rest[pos + 2..];
            if size == 0 || rest.len() < size {
                break;
            }
            decoded.extend_from_slice(&rest[..size]);
            rest = &rest[size..];
            if rest.starts_with(b"\r\n") {
                rest = &rest[2..];
            }
        }
        format!("{headers}{}", String::from_utf8_lossy(&decoded))
    }

    fn write_http_json(stream: &mut std::net::TcpStream, status: &str, body: &str) {
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).unwrap();
        stream.flush().unwrap();
    }

    #[test]
    fn normalizes_chat_completions_endpoint() {
        assert_eq!(
            chat_completions_endpoint("").unwrap(),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_endpoint("https://api.openai.com/v1/").unwrap(),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_endpoint("http://localhost:11434/v1/chat/completions").unwrap(),
            "http://localhost:11434/v1/chat/completions"
        );
        assert!(chat_completions_endpoint("ftp://example.com").is_err());
    }

    #[test]
    fn extracts_api_error_messages() {
        let body = r#"{"error":{"message":"Incorrect API key provided"}}"#;
        assert_eq!(
            format_api_error(401, body),
            "API error (401): Incorrect API key provided"
        );
    }

    #[test]
    fn executes_tool_calls_against_workspace_and_returns_reply() {
        let directory = tempfile::tempdir().unwrap();
        let db_path = directory.path().join(config::DATABASE_FILE);
        let repository = Repository::open(&db_path).unwrap();
        drop(repository);

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();

        let server = std::thread::spawn(move || {
            let (mut first_stream, _) = listener.accept().unwrap();
            let first_req = read_http_request(&mut first_stream);
            assert!(
                first_req
                    .to_ascii_lowercase()
                    .contains("authorization: bearer sk-test-123")
            );
            assert!(first_req.contains("create_page"));
            let first_reply = json!({
                "choices": [{
                    "message": {
                        "role": "assistant",
                        "content": null,
                        "tool_calls": [{
                            "id": "call_1",
                            "type": "function",
                            "function": {
                                "name": "create_page",
                                "arguments": "{\"title\":\"API Created Page\"}"
                            }
                        }]
                    }
                }]
            })
            .to_string();
            write_http_json(&mut first_stream, "200 OK", &first_reply);

            let (mut second_stream, _) = listener.accept().unwrap();
            let second_req = read_http_request(&mut second_stream);
            let (_, body) = second_req.split_once("\r\n\r\n").unwrap();
            let parsed: Value = serde_json::from_str(body).unwrap();
            let messages = parsed["messages"].as_array().unwrap();
            assert!(
                messages
                    .iter()
                    .any(|msg| msg["role"] == "tool" && msg["tool_call_id"] == "call_1")
            );
            let second_reply = json!({
                "choices": [{
                    "message": {
                        "role": "assistant",
                        "content": "Sayfa olusturuldu."
                    }
                }]
            })
            .to_string();
            write_http_json(&mut second_stream, "200 OK", &second_reply);
        });

        let request = RunRequest {
            provider: AssistantProvider::OpenAiApi,
            prompt: "Create a page".into(),
            system_prompt: "You are Noteon Assistant.".into(),
            history: Vec::new(),
            user_message: "Create a page".into(),
            images: Vec::new(),
            data_directory: directory.path().to_path_buf(),
            model: "gpt-4o".into(),
            effort: "high".into(),
            api_base_url: format!("http://{address}/v1"),
            api_key: "sk-test-123".into(),
            context: None,
        };

        let (sender, receiver) = mpsc::channel();
        let cancel = AtomicBool::new(false);
        run(&request, &sender, &cancel).unwrap();
        server.join().unwrap();

        let events: Vec<RunEvent> = receiver.try_iter().collect();
        assert!(
            events
                .iter()
                .any(|e| matches!(e, RunEvent::SnapshotReady(_)))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, RunEvent::ToolCall(name) if name == "create_page"))
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, RunEvent::Message(text) if text == "Sayfa olusturuldu."))
        );

        let repository = Repository::open(&db_path).unwrap();
        let pages = repository.list_pages().unwrap();
        assert!(pages.iter().any(|page| page.title == "API Created Page"));
    }
}
