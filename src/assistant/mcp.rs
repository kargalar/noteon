use std::io::{BufRead, Write};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use crate::config;
use crate::error::Result;

use super::tools::{ToolHost, definitions};

const FALLBACK_PROTOCOL_VERSION: &str = "2025-06-18";

pub fn serve() -> Result<()> {
    let database = config::data_directory()?.join(config::DATABASE_FILE);
    let mut host = ToolHost::open(&database)?;
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(response) = handle_message(&mut host, &message) {
            writeln!(stdout, "{response}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

pub(crate) fn handle_message(host: &mut ToolHost, message: &Value) -> Option<Value> {
    let id = message.get("id")?.clone();
    let method = message.get("method").and_then(Value::as_str).unwrap_or("");
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => initialize_result(&params),
        "tools/list" => json!({ "tools": definitions() }),
        "tools/call" => call_tool(host, &params),
        "ping" => json!({}),
        _ => return Some(error_response(id, -32601, "Method not found")),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn initialize_result(params: &Value) -> Value {
    let version = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or(FALLBACK_PROTOCOL_VERSION);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": {} },
        "serverInfo": { "name": "noteon", "version": env!("CARGO_PKG_VERSION") },
    })
}

fn call_tool(host: &mut ToolHost, params: &Value) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let arguments = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let content =
        if name == "view_page_image" {
            host.view_page_image(&arguments).map(|(metadata, jpeg)| vec![
            json!({ "type": "text", "text": metadata.to_string() }),
            json!({ "type": "image", "mimeType": "image/jpeg", "data": STANDARD.encode(jpeg) }),
        ])
        } else {
            host.call(name, &arguments)
                .map(|value| vec![json!({ "type": "text", "text": value.to_string() })])
        };
    match content {
        Ok(content) => json!({ "content": content, "isError": false }),
        Err(error) => {
            json!({ "content": [{ "type": "text", "text": error.to_string() }], "isError": true })
        }
    }
}

fn error_response(id: Value, code: i32, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::model::BlockKind;
    use crate::storage::Repository;

    #[test]
    fn reads_and_reuses_page_images_through_mcp() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("workspace").join("noteon.sqlite");
        let mut repo = Repository::open(&database).unwrap();
        let source = repo.create_page(None, "Reference").unwrap();
        let destination = repo.create_page(None, "Draft").unwrap();
        let image_path = directory.path().join("a_linked_image.png");
        image::RgbImage::from_pixel(60, 30, image::Rgb([215, 50, 20]))
            .save(&image_path)
            .unwrap();
        let image_path = image_path.to_str().unwrap();
        let mut host = ToolHost::open(&database).unwrap();
        let mut call = |name, arguments| {
            handle_message(&mut host, &json!({
                "id": 1, "method": "tools/call", "params": { "name": name, "arguments": arguments }
            })).unwrap()["result"].clone()
        };

        let insert = json!({
            "page_id": destination, "blocks": [{"kind": "image", "content": image_path}]
        });
        assert_eq!(call("insert_content", insert.clone())["isError"], true);
        repo.append_blocks_with_styles(
            source,
            0,
            &[
                (BlockKind::Image, image_path.into(), false, Vec::new()),
                (BlockKind::Image, image_path.into(), false, Vec::new()),
            ],
        )
        .unwrap();
        let listing = call("list_page_images", json!({ "page_id": source, "limit": 1 }));
        let listing: Value =
            serde_json::from_str(listing["content"][0]["text"].as_str().unwrap()).unwrap();
        let block = &listing["images"][0]["block_id"];
        assert_eq!(listing["images"][0]["name"], "a_linked_image.png");
        assert_eq!(listing["images"].as_array().unwrap().len(), 1);
        assert_eq!(listing["next_offset"], 1);
        assert_eq!(
            call(
                "view_page_image",
                json!({ "page_id": destination, "block_id": block })
            )["isError"],
            true
        );
        let result = call(
            "view_page_image",
            json!({ "page_id": source, "block_id": block }),
        );
        assert_eq!(result["isError"], false);
        let image = &result["content"][1];
        assert_eq!(image["type"], "image");
        assert_eq!(image["mimeType"], "image/jpeg");
        let bytes = STANDARD.decode(image["data"].as_str().unwrap()).unwrap();
        let actual = image::load_from_memory(&bytes).unwrap().into_rgb8();
        assert_eq!(actual.dimensions(), (60, 30));
        assert!(actual.get_pixel(0, 0).0[0] > 200);

        let inserted = call("insert_content", insert);
        assert_eq!(inserted["isError"], false, "{inserted}");
        assert_eq!(
            repo.blocks(destination, 0, 1).unwrap()[0].content,
            image_path
        );
        let edit = call(
            "set_page_cover_image",
            json!({
                "page_id": destination, "source": { "page_id": source, "block_id": block }
            }),
        );
        assert_eq!(edit["isError"], false, "{edit}");
        let cover = call("view_page_image", json!({ "page_id": destination }));
        assert_eq!(cover["content"][1]["data"], image["data"]);
        assert_eq!(
            call(
                "set_page_cover_image",
                json!({ "page_id": destination, "source": null })
            )["isError"],
            false
        );
        assert!(repo.page(destination).unwrap().cover_image.is_none());
    }

    #[test]
    fn lists_tools_and_reports_errors_as_tool_results() {
        let directory = tempfile::tempdir().unwrap();
        let mut host = ToolHost::open(&directory.path().join("t.sqlite")).unwrap();
        let list = handle_message(
            &mut host,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
        )
        .unwrap();
        assert!(list["result"]["tools"].as_array().unwrap().len() > 15);
        let call = handle_message(
            &mut host,
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "read_page", "arguments": {} } }),
        )
        .unwrap();
        assert_eq!(call["result"]["isError"], true);
        assert!(
            handle_message(
                &mut host,
                &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
            )
            .is_none()
        );
    }
}
