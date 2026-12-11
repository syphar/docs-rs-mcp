/// Loaded docs are millions of small allocations; mimalloc handles them
/// much faster than the system allocator.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    docs_rs_mcp::main().await
}
