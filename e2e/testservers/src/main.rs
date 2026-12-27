mod rich;
mod servers;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    servers::run().await
}

