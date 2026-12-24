use serde_json::{Value, json};
use warp_multi_agent_api::call_mcp_tool_result::{self, success};
use warp_multi_agent_api::mcp_resource_content;

use super::*;

fn convert_mcp_success(response: Value) -> Vec<success::Result> {
    let result = serde_json::from_value(response).expect("应为有效的 MCP 响应");
    let result =
        api::request::input::tool_call_result::Result::try_from(CallMCPToolResult::Success {
            result,
        })
        .expect("应能转换 MCP 响应");
    let api::request::input::tool_call_result::Result::CallMcpTool(result) = result else {
        panic!("应为 MCP 工具结果");
    };
    let Some(call_mcp_tool_result::Result::Success(success)) = result.result else {
        panic!("应为成功的 MCP 工具结果");
    };
    success.results
}

#[test]
fn mcp_success_preserves_structured_records_alongside_content() {
    let records = json!({"runs": [{"id": "run-1"}, {"id": "run-中文-2"}]});
    let results = convert_mcp_success(json!({
        "content": [
            {"type": "text", "text": "Found two runs."},
            {"type": "image", "data": "aW1hZ2U=", "mimeType": "image/png"},
            {"type": "resource", "resource": {
                "uri": "test://run-log", "text": "Complete", "mimeType": "text/plain"
            }}
        ],
        "structuredContent": records,
    }));

    let [summary, image, resource, structured] = results.as_slice() else {
        panic!("应保留四个结果，实际为 {results:?}");
    };
    assert_eq!(
        summary.result,
        Some(success::result::Result::Text(success::result::Text {
            text: "Found two runs.".into(),
        })),
    );
    assert_eq!(
        image.result,
        Some(success::result::Result::Image(success::result::Image {
            data: b"aW1hZ2U=".to_vec(),
            mime_type: "image/png".into(),
        })),
    );
    assert_eq!(
        resource.result,
        Some(success::result::Result::Resource(api::McpResourceContent {
            uri: "test://run-log".into(),
            content_type: Some(mcp_resource_content::ContentType::Text(
                mcp_resource_content::Text {
                    content: "Complete".into(),
                    mime_type: "text/plain".into(),
                },
            )),
        })),
    );
    let Some(success::result::Result::Text(text)) = &structured.result else {
        panic!("结构化记录应作为 JSON 文本保留");
    };
    assert_eq!(serde_json::from_str::<Value>(&text.text).unwrap(), records);
}

#[test]
fn mcp_success_with_only_structured_content_produces_a_text_result() {
    let results = convert_mcp_success(json!({
        "content": [],
        "structuredContent": {"id": "run-1"},
    }));

    assert_eq!(
        results,
        vec![success::Result {
            result: Some(success::result::Result::Text(success::result::Text {
                text: r#"{"id":"run-1"}"#.into(),
            })),
        }],
    );
}

#[test]
fn mcp_success_without_structured_content_keeps_existing_text_only() {
    let results = convert_mcp_success(json!({
        "content": [{"type": "text", "text": "Complete"}],
    }));

    assert_eq!(
        results,
        vec![success::Result {
            result: Some(success::result::Result::Text(success::result::Text {
                text: "Complete".into(),
            })),
        }],
    );
}

#[test]
fn mcp_tool_result_preserves_embedded_resource_contents() {
    let result = convert_mcp_tool_call_result(rmcp::model::CallToolResult::success(vec![
        rmcp::model::ContentBlock::resource(rmcp::model::ResourceContents::text(
            "资源正文",
            "file:///report.txt",
        )),
    ]));

    let api::call_mcp_tool_result::Result::Success(success) = result else {
        panic!("成功的 MCP 工具结果应保留为成功");
    };
    assert_eq!(success.results.len(), 1);
    let Some(api::call_mcp_tool_result::success::result::Result::Resource(resource)) =
        &success.results[0].result
    else {
        panic!("内嵌资源应保留为资源内容");
    };
    assert_eq!(resource.uri, "file:///report.txt");
    let Some(api::mcp_resource_content::ContentType::Text(text)) = &resource.content_type else {
        panic!("文本资源应保留文本内容");
    };
    assert_eq!(text.content, "资源正文");
}

#[test]
fn read_files_partial_success_converts_failed_files() {
    let result =
        api::request::input::tool_call_result::Result::try_from(ReadFilesResult::Success {
            files: vec![FileContext::new(
                "/tmp/success.txt".to_string(),
                AnyFileContent::StringContent("hello".to_string()),
                None,
                None,
            )],
            failed_files: vec![ReadFilesFailedFile {
                path: "/tmp/missing.txt".to_string(),
                message: "File not found or could not be read".to_string(),
            }],
        })
        .expect("read_files success should convert");

    let api::request::input::tool_call_result::Result::ReadFiles(result) = result else {
        panic!("expected read_files result");
    };

    let Some(api::read_files_result::Result::AnyFilesSuccess(success)) = result.result else {
        panic!("expected any files success result");
    };

    assert_eq!(success.files.len(), 1);
    assert_eq!(success.failed_reads.len(), 1);
    assert_eq!(success.failed_reads[0].path, "/tmp/missing.txt");
    assert_eq!(
        success.failed_reads[0].message,
        "File not found or could not be read"
    );
}

#[test]
fn ask_user_question_skipped_by_auto_approve_converts_to_skipped_answers() {
    let result = api::request::input::tool_call_result::Result::from(
        AskUserQuestionResult::SkippedByAutoApprove {
            question_ids: vec!["q1".to_string(), "q2".to_string()],
        },
    );

    let api::request::input::tool_call_result::Result::AskUserQuestion(result) = result else {
        panic!("expected ask_user_question result");
    };

    let Some(api::ask_user_question_result::Result::Success(success)) = result.result else {
        panic!("expected success result");
    };

    assert_eq!(success.answers.len(), 2);
    assert_eq!(success.answers[0].question_id, "q1");
    assert_eq!(success.answers[1].question_id, "q2");
    assert!(matches!(
        success.answers[0].answer,
        Some(AskUserQuestionAnswer::Skipped(()))
    ));
    assert!(matches!(
        success.answers[1].answer,
        Some(AskUserQuestionAnswer::Skipped(()))
    ));
}
