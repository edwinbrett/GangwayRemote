mod agent;
mod drives;
mod gateway;
mod rich;
mod servers;
mod vnc;
mod sftp;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    servers::run().await
}

