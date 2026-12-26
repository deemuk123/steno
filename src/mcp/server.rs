use crate::build_codec;
use rmcp::{
    handler::server::wrapper::Parameters,
    model::{Implementation, ServerCapabilities, ServerInfo},
    schemars, tool, tool_handler, tool_router, ServerHandler,
};

// ── Input schemas ────────────────────────────────────────────────────────────

#[derive(Debug, serde::Deserialize, schemars::JsonSchema)]
pub struct TextInput {
    #[schemars(description = "The text to process")]
    pub text: String,
}

// ── Server ───────────────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct StenoServer;

// A tool that fails returns `Err`, which reaches the client as a result with
// `isError: true` and the message as its text.
#[tool_router]
impl StenoServer {
    #[tool(
        description = "Shorten text by replacing common phrases with short codes. Returns the shortened text with a steno header; steno_decompress restores the original exactly. Measured in LLM tokens this usually saves nothing, and text passed to this tool is already in the conversation, so do not use it to save context."
    )]
    fn steno_compress(
        &self,
        Parameters(TextInput { text }): Parameters<TextInput>,
    ) -> Result<String, String> {
        // Nothing may be added to the output: steno_decompress has to return the exact original.
        build_codec()
            .compress(&text)
            .map(|out| out.text)
            .map_err(|e| e.to_string())
    }

    #[tool(
        description = "Restore text produced by steno_compress to the exact original. Needs the same dictionaries that were installed when it was compressed."
    )]
    fn steno_decompress(
        &self,
        Parameters(TextInput { text }): Parameters<TextInput>,
    ) -> Result<String, String> {
        build_codec().decompress(&text).map_err(|e| e.to_string())
    }

    #[tool(
        description = "Report what steno_compress would do to a text without changing it: original size, shortened size and the difference, in bytes (not tokens). A negative saving means the output would be larger."
    )]
    fn steno_stats(
        &self,
        Parameters(TextInput { text }): Parameters<TextInput>,
    ) -> Result<String, String> {
        build_codec()
            .compress(&text)
            .map(|out| {
                format!(
                    "original:   {} bytes\ncompressed: {} bytes\nsaved:      {}",
                    out.original_len,
                    out.compressed_len,
                    out.saved_text()
                )
            })
            .map_err(|e| e.to_string())
    }
}

#[tool_handler]
impl ServerHandler for StenoServer {
    fn get_info(&self) -> ServerInfo {
        // Report this program's own name and version, not the MCP library's.
        ServerInfo::new(ServerCapabilities::builder().enable_tools().build()).with_server_info(
            Implementation::new(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION")),
        )
    }
}

// ── Entry point ──────────────────────────────────────────────────────────────

pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
    use rmcp::{transport::stdio, ServiceExt};

    // All logs go to stderr — stdout is reserved for MCP protocol messages
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env()
                .add_directive(tracing::Level::WARN.into()),
        )
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    tracing::info!("steno MCP server starting");

    let service = StenoServer
        .serve(stdio())
        .await
        .inspect_err(|e| tracing::error!("steno MCP server error: {:?}", e))?;

    service.waiting().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_server_reports_its_own_name_and_version() {
        let info = StenoServer.get_info();
        assert_eq!(info.server_info.name, env!("CARGO_PKG_NAME"));
        assert_eq!(info.server_info.version, env!("CARGO_PKG_VERSION"));
        assert!(info.capabilities.tools.is_some());
    }
}
