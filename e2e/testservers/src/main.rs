mod agent;
mod rich;
mod servers;
mod sftp;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    servers::run().await
}

