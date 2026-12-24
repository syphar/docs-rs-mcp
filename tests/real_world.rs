//! Real CLI calls against docs.rs, each with its own empty cache dir. They
//! pin crate versions, so results only change with our code or a docs.rs
//! rebuild. All cases together download about 100 crates, among them
//! aws-sdk-ec2 and all of bevy's.

use docs_rs_mcp::{Config, Context, run_command};
use test_case::test_case;

/// What the CLI prints: the result as JSON, or `error: <message>`.
async fn run(args: &[&str]) -> String {
    let cache_dir = tempfile::tempdir().unwrap();
    let config = Config {
        cache_dir: cache_dir.path().to_path_buf(),
        log_dir: None,
    };
    let context = Context::new(config).await.unwrap();
    match run_command(&context, args).await {
        Ok(result) => match result.structured_content {
            Some(value) => value.to_string(),
            None => result
                .content
                .iter()
                .filter_map(|block| block.as_text().map(|text| text.text.clone()))
                .collect(),
        },
        Err(message) => format!("error: {message}"),
    }
}

// tokio
#[test_case(&["search-items", "tokio", "1.54.1", "--query", "spawn_blocking", "--limit", "1"],
    &[r#""path":"tokio::task::spawn_blocking""#], &[]; "free function ranks before methods")]
#[test_case(&["get-item", "tokio", "1.54.1", "tokio::sync::Mutex::lock", "--verbosity", "signature"],
    &["async fn lock(&self)"], &["CfgTrace"]; "method via importable path")]
#[test_case(&["get-item", "tokio", "1.54.1", "Mutex"],
    &["paths start with the crate name (tokio::...)"], &[]; "hint at the crate prefix")]
// axum
#[test_case(&["get-item", "axum", "0.8.9", "axum::routing::Router", "--verbosity", "signature"],
    &[r#""path":"axum::Router""#, "pub struct Router<S = ()>"], &[]; "canonical path shows the importable one")]
#[test_case(&["get-item", "axum", "0.8.9", "axum::extract::Json", "--verbosity", "signature"],
    &[r#""path":"axum::Json""#], &[]; "shortest importable path")]
#[test_case(&["get-item", "axum", "0.8.9", "axum::body::Bytes", "--verbosity", "signature"],
    &[r#""source_crate":"bytes""#, r#""source_path":"bytes::Bytes""#], &[]; "re-export from another crate")]
#[test_case(&["list-module", "axum", "0.8.9", "axum::http"],
    &[r#""source_crate":"http""#, r#""name":"HeaderMap""#], &[]; "module re-exported from another crate")]
#[test_case(&["list-impls", "axum", "0.8.9", "axum::Json"],
    &[r#""trait_path":"axum::extract::FromRef""#], &["axum_core::"]; "other crates' traits by local path")]
#[test_case(&["get-item", "axum", "0.8.9", "axum::Json::fmt", "--verbosity", "signature"],
    &["fn fmt(&self"], &["$crate"]; "no crate placeholder in signatures")]
// futures, clap, thiserror, rayon, anyhow
#[test_case(&["search-items", "futures", "0.3.31", "--query", "join_all", "--limit", "1"],
    &[r#""path":"futures::future::join_all""#], &[]; "search through re-exported crates")]
#[test_case(&["search-items", "clap", "4.5.53", "--query", "Parser", "--limit", "1"],
    &[r#""path":"clap::Parser""#], &[]; "search through a glob re-export")]
#[test_case(&["get-item", "clap", "4.5.53", "clap::Parser::parse", "--verbosity", "signature"],
    &["fn parse() -> Self", r#""source_crate":"clap_builder""#], &[]; "follow a glob re-export")]
#[test_case(&["get-item", "clap", "4.5.53", "clap::builder::Nope"],
    &["error: item not found: clap::builder::Nope"], &[]; "not found names the asked path")]
#[test_case(&["get-item", "thiserror", "2.0.17", "thiserror::Error", "--verbosity", "signature"],
    &[r#""path":"thiserror::Error""#, "#[derive(Error)]"], &[]; "proc macro derive")]
#[test_case(&["get-item", "rayon", "1.11.0", "rayon::prelude", "--verbosity", "signature"],
    &["pub mod prelude;"], &[]; "module")]
#[test_case(&["search-items", "anyhow", "1.0.100", "--query", "context"],
    &[r#""path":"anyhow::Context::context""#], &["core::option::Option::context"]; "no members of foreign types")]
// list_methods
#[test_case(&["list-methods", "tokio", "1.54.1", "tokio::sync::Mutex", "--query", "LOCK"],
    &[r#""name":"lock""#], &[r#""summary""#, r#""name":"new""#]; "methods by name, without summaries")]
#[test_case(&["list-methods", "tokio", "1.54.1", "tokio::sync::Mutex", "--query", "lock", "--verbosity", "full"],
    &[r#""name":"lock""#, r#""summary""#], &[]; "methods with summaries")]
// a path that exists under another path
#[test_case(&["list-methods", "ferridriver", "0.9.0", "ferridriver::Keyboard"],
    &["did you mean ferridriver::page::Keyboard"], &[]; "same name under another path")]
// crates without modules
#[test_case(&["crate-overview", "defer", "0.2.1"],
    &[r#""root_items":[{"#, r#""kind":"macro","name":"defer""#], &[]; "root items of a crate without modules")]
// big crates
#[test_case(&["search-items", "bevy", "0.20.1", "--query", "Query", "--limit", "1"],
    &[r#""path":"bevy::ecs::system::Query""#], &[]; "bevy search through nested re-exports")]
#[test_case(&["get-item", "bevy", "0.20.1", "bevy::log::tracing::field::Visit", "--verbosity", "signature"],
    &[r#""source_path":"tracing_core::field::Visit""#, "pub trait Visit"], &[]; "bevy four crates deep")]
#[test_case(&["get-item", "winapi", "0.3.9", "winapi::um::winuser::MessageBoxW", "--verbosity", "signature"],
    &["fn MessageBoxW(", r#""target_fallback":true"#], &[]; "windows-only crate falls back")]
#[test_case(&["search-items", "aws-sdk-ec2", "1.289.0", "--query", "DescribeInstances", "--limit", "1"],
    &[r#""path":"aws_sdk_ec2::operation::describe_instances::DescribeInstances""#], &[]; "aws-sdk-ec2 search")]
#[test_case(&["get-item", "aws-sdk-ec2", "1.289.0", "aws_sdk_ec2::Client::describe_instances", "--verbosity", "signature"],
    &["fn describe_instances(&self)"], &[]; "aws-sdk-ec2 method")]
#[test_case(&["search-items", "aws-sdk-s3", "1.165.0", "--query", "PutObject", "--limit", "1"],
    &[r#""path":"aws_sdk_s3::operation::put_object::PutObject""#], &[]; "aws-sdk-s3 search")]
#[test_case(&["search-items", "web-sys", "0.3.107", "--query", "HtmlCanvasElement", "--limit", "1"],
    &[r#""path":"web_sys::HtmlCanvasElement""#], &[]; "web-sys search")]
// members, cfg, crate paths
#[test_case(&["get-item", "http", "1.3.1", "http::StatusCode::NOT_FOUND", "--verbosity", "signature"],
    &["pub const NOT_FOUND: StatusCode;"], &[r#""inner""#]; "assoc const")]
#[test_case(&["get-item", "serde_json", "1.0.145", "serde_json::Value::String", "--verbosity", "signature"],
    &[r#""signature":"String("#], &[r#""inner""#]; "enum variant")]
#[test_case(&["get-item", "tower", "0.5.2", "tower::Service::Future", "--verbosity", "signature"],
    &["type Future: Future<Output = Result<Self::Response, Self::Error>>;"], &[r#""inner""#]; "assoc type")]
#[test_case(&["get-item", "http", "1.3.1", "http::request::Parts::headers", "--verbosity", "signature"],
    &["pub headers: http::header::HeaderMap<http::header::HeaderValue>"], &["crate::"]; "struct field")]
#[test_case(&["get-item", "nix", "0.30.1", "nix::unistd::fork", "--verbosity", "signature"],
    &[r#""cfg":"feature = \"process\"""#, "nix::Result<ForkResult>"], &["<cfg"]; "feature requirement")]
#[test_case(&["list-methods", "itertools", "0.14.0", "itertools::Itertools"],
    &["error: itertools::Itertools is a trait, not a type"], &[]; "list methods of a trait")]
// modules with several glob re-exports
#[test_case(&["get-item", "polars", "0.55.2", "polars::prelude::CsvReader", "--verbosity", "signature"],
    &[r#""path":"polars::prelude::CsvReader""#, r#""source_crate":"polars-io""#], &[]; "item behind the second glob")]
#[test_case(&["get-item", "polars", "0.55.2", "polars::prelude::LazyFrame", "--verbosity", "signature"],
    &["error: polars::prelude::LazyFrame is not in these docs", "crate polars-lazy 0.55.2"], &[]; "glob into a crate without docs")]
#[test_case(&["get-item", "leptos", "0.8.23", "leptos::prelude::signal", "--verbosity", "signature"],
    &["fn signal<T: Send + Sync + 'static>(value: T)", r#""source_crate":"reactive_graph""#], &[]; "external glob behind an in-crate glob")]
#[test_case(&["get-item", "futures", "0.3.31", "futures::prelude::future::AbortHandle", "--verbosity", "signature"],
    &["pub struct AbortHandle", r#""source_crate":"futures-util""#], &[]; "module re-exported again inside the crate")]
#[test_case(&["search-items", "futures", "0.3.31", "--query", "AbortHandle", "--kind", "struct"],
    &[r#""path":"futures::prelude::future::AbortHandle""#], &[]; "search through a module re-exported again")]
// rustdoc's JSON has the `pub use`, but not the struct
#[test_case(&["get-item", "tokio", "1.54.1", "tokio::net::UnixDatagram"],
    &["error: tokio::net::UnixDatagram exists"], &["item not found"]; "item missing from the rustdoc json")]
// `#[doc(hidden)] pub use` in the preludes: not in rustdoc's JSON at all
#[test_case(&["get-item", "bevy", "0.20.1", "bevy::prelude::Component"],
    &["error: item not found: bevy::prelude::Component; did you mean bevy::ecs::component::Component", "#[doc(hidden)]"], &[]; "hidden prelude item names its real path")]
#[test_case(&["get-item", "bevy", "0.20.1", "bevy::prelude::Commands::spawn"],
    &["did you mean bevy::ecs::system::Commands::spawn"], &[]; "hidden prelude member names its real path")]
// big listings, attributes, typos
#[test_case(&["list-module", "aws-sdk-ec2", "1.289.0", "aws_sdk_ec2::types"],
    &[r#""total_entries":1589"#], &[]; "module listing is limited")]
#[test_case(&["list-methods", "aws-sdk-ec2", "1.289.0", "aws_sdk_ec2::Client", "--limit", "5"],
    &[r#""total_methods":927"#], &[]; "method listing is limited")]
#[test_case(&["get-item", "serde", "1.0.228", "serde::de::DeserializeOwned", "--verbosity", "signature"],
    &["pub trait DeserializeOwned: for<'de> Deserialize<'de> {}"], &["#[attr = "]; "empty trait, no internal attributes")]
#[test_case(&["get-item", "tokio", "1.54.1", "tokio", "--verbosity", "signature"],
    &["pub mod tokio;"], &["LintCheck", "doc(test("]; "no rustdoc settings in attributes")]
#[test_case(&["search-items", "tokio", "1.54.1", "--query", "Mutx"],
    &[r#""did_you_mean":["Mutex""#], &[]; "typo gets suggestions")]
#[test_case(&["find-examples", "clap", "4.5.53", "--name", "quick_derive"],
    &["error: example `quick_derive` not found; closest: 01_quick_derive"], &[]; "example typo gets suggestions")]
// signatures and metadata
#[test_case(&["get-item", "md-5", "0.10.6", "md5::Md5", "--verbosity", "signature"],
    &["pub type Md5 = digest::core_api::CoreWrapper<Md5Core>;"], &[]; "lib name differs from crate name")]
#[test_case(&["get-item", "arrayvec", "0.7.6", "arrayvec::ArrayVec", "--verbosity", "signature"],
    &["pub struct ArrayVec<T, const CAP: usize>"], &[]; "const generics")]
#[test_case(&["get-item", "axum", "0.8.9", "axum::extract::FromRequestParts::from_request_parts", "--verbosity", "signature"],
    &["-> impl Future<Output = Result<Self, Self::Rejection>> + Send"], &[]; "async fn in trait")]
#[test_case(&["get-item", "chrono", "0.4.42", "chrono::NaiveDateTime::from_timestamp", "--verbosity", "signature"],
    &["use `DateTime::from_timestamp` instead"], &[]; "deprecation note")]
#[test_case(&["get-item", "tokio", "1.54.1", "tokio::net::UnixStream", "--target", "x86_64-pc-windows-msvc", "--verbosity", "signature"],
    &[r#""target_fallback":true"#, r#""cfg":"all(unix, feature = \"net\")""#], &[]; "other target falls back with cfg")]
#[test_case(&["get-item", "libc", "0.2.177", "libc::malloc", "--verbosity", "signature"],
    &[r#"unsafe extern \"C\" fn malloc(size: size_t) -> *mut c_void"#], &[]; "extern fn")]
#[test_case(&["list-implementors", "bytes", "1.11.1", "bytes::Buf"],
    &["impl Buf for &[u8]"], &[]; "implementors on references")]
#[test_case(&["resolve-version", "bevy", "0.17.0-rc.1"],
    &[r#""version":"0.17.0-rc.1""#], &[]; "prerelease version")]
// versions
#[test_case(&["get-item", "tokio", "0.1.22", "tokio::spawn"],
    &["error: docs.rs has tokio 0.1.22, but no rustdoc JSON for it"], &[]; "release without rustdoc json")]
#[test_case(&["resolve-version", "serde", "2.0"],
    &["error: docs.rs has no version of serde matching ^2.0"], &[]; "no matching version")]
#[tokio::test]
async fn real_world(args: &[&str], contains: &[&str], not_contains: &[&str]) {
    let output = run(args).await;
    for expected in contains {
        assert!(
            output.contains(expected),
            "missing {expected:?} in:\n{output}"
        );
    }
    for unexpected in not_contains {
        assert!(
            !output.contains(unexpected),
            "unexpected {unexpected:?} in:\n{output}"
        );
    }
}

#[test_case(&["list-implementors", "axum", "0.8.9", "axum::extract::FromRequestParts"], 20; "axum's and axum-core's implementors")]
#[test_case(&["list-implementors", "tower", "0.5.2", "tower::Service"], 30; "tower's and tower-service's implementors")]
#[tokio::test]
async fn implementors_from_both_crates(args: &[&str], at_least: usize) {
    let output = run(args).await;
    let value: serde_json::Value = serde_json::from_str(&output).expect(&output);
    let found = value["implementors"].as_array().map_or(0, Vec::len);
    assert!(found > at_least, "{found} implementors in:\n{output}");
}
