// Uses the client's drives, as programs on a server would. D runs it: the first drive may be changed,
// and the second only read.
use ironrdp::{pdu::PduResult, server::*};
use ironrdp_rdpdr::pdu::efs::*;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

use crate::rich::Remote;

#[derive(Debug, Default)]
struct Reply {
    status: u32,
    file: u32,
    data: Vec<u8>,
    name: Option<String>,
    size: i64,
}

#[derive(Debug, Default)]
pub struct Shared {
    ids: Vec<u32>,
    replies: Option<UnboundedSender<Reply>>,
}

#[derive(Debug)]
struct Backend(Remote);
ironrdp_core::impl_as_any!(Backend);

impl RdpdrServerFactory for Remote {
    fn build_backend(&self) -> Box<dyn RdpdrServerBackend> {
        Box::new(Backend(self.clone()))
    }
}

impl Backend {
    fn reply(&self, io: &DeviceIoResponse, mut reply: Reply) -> PduResult<()> {
        reply.status = u32::from(io.io_status);
        if let Some(tx) = &self.0.drives.lock().unwrap().replies {
            let _ = tx.send(reply);
        }
        Ok(())
    }
}

impl RdpdrServerBackend for Backend {
    fn on_device_announce(&mut self, devices: &[DeviceAnnounceHeader]) -> Vec<(u32, bool)> {
        let mut shared = self.0.drives.lock().unwrap();
        shared.ids = devices.iter().map(|d| d.device_id()).collect();
        let names: Vec<_> = devices.iter().map(|d| String::from_utf8_lossy(d.device_data()).trim_end_matches('\0').to_owned()).collect();
        println!("rdp drives {names:?}");
        devices.iter().map(|d| (d.device_id(), true)).collect()
    }
    fn on_device_remove(&mut self, _: &[u32]) {}
    fn on_client_name(&mut self, _: &str) {}
    fn on_create_complete(&mut self, r: &DeviceCreateResponse) -> PduResult<()> {
        self.reply(&r.device_io_reply, Reply { file: r.file_id, ..Default::default() })
    }
    fn on_close_complete(&mut self, r: &DeviceCloseResponse) -> PduResult<()> {
        self.reply(&r.device_io_response, Reply::default())
    }
    fn on_read_complete(&mut self, r: &DeviceReadResponse) -> PduResult<()> {
        self.reply(&r.device_io_reply, Reply { data: r.read_data.clone(), ..Default::default() })
    }
    fn on_write_complete(&mut self, r: &DeviceWriteResponse) -> PduResult<()> {
        self.reply(&r.device_io_reply, Reply { size: r.length.into(), ..Default::default() })
    }
    fn on_flush_buffers_complete(&mut self, r: &DeviceFlushBuffersResponse) -> PduResult<()> {
        self.reply(&r.device_io_response, Reply::default())
    }
    fn on_device_control_complete(&mut self, r: &DeviceControlResponse) -> PduResult<()> {
        self.reply(&r.device_io_reply, Reply::default())
    }
    fn on_query_information_complete(&mut self, r: &ClientDriveQueryInformationResponse) -> PduResult<()> {
        let size = match &r.buffer {
            Some(FileInformationClass::Standard(s)) => s.end_of_file,
            _ => 0,
        };
        self.reply(&r.device_io_response, Reply { size, ..Default::default() })
    }
    fn on_set_information_complete(&mut self, r: &ClientDriveSetInformationResponse) -> PduResult<()> {
        self.reply(r.device_io_reply(), Reply::default())
    }
    fn on_query_directory_complete(&mut self, r: &ClientDriveQueryDirectoryResponse) -> PduResult<()> {
        let name = match &r.buffer {
            Some(FileInformationClass::BothDirectory(f)) => Some(f.file_name.clone()),
            _ => None,
        };
        self.reply(&r.device_io_reply, Reply { name, ..Default::default() })
    }
    fn on_notify_change_directory_complete(&mut self, r: &ClientDriveNotifyChangeDirectoryResponse) -> PduResult<()> {
        self.reply(&r.device_io_reply, Reply::default())
    }
    fn on_query_volume_information_complete(&mut self, r: &ClientDriveQueryVolumeInformationResponse) -> PduResult<()> {
        let (name, size) = match &r.buffer {
            Some(FileSystemInformationClass::FileFsVolumeInformation(v)) => (Some(v.volume_label.to_string()), 0),
            Some(FileSystemInformationClass::FileFsSizeInformation(s)) => (None, s.available_alloc_units),
            _ => (None, 0),
        };
        self.reply(&r.device_io_reply, Reply { name, size, ..Default::default() })
    }
    fn on_lock_control_complete(&mut self, r: &ClientDriveLockControlResponse) -> PduResult<()> {
        self.reply(&r.device_io_reply, Reply::default())
    }
    fn on_query_security_complete(&mut self, r: &ClientDriveQuerySecurityResponse) -> PduResult<()> {
        self.reply(&r.device_io_response, Reply::default())
    }
    fn on_set_security_complete(&mut self, r: &ClientDriveSetSecurityResponse) -> PduResult<()> {
        self.reply(&r.device_io_response, Reply::default())
    }
}

struct Script {
    remote: Remote,
    replies: UnboundedReceiver<Reply>,
    device: u32,
}

impl Script {
    async fn ask(&mut self, message: RdpdrServerMessage) -> Reply {
        crate::rich::send(&self.remote.events, ServerEvent::Rdpdr(message));
        self.replies.recv().await.unwrap_or_default()
    }

    async fn open(&mut self, path: &str, desired_access: DesiredAccess, create_disposition: CreateDisposition, folder: bool) -> Reply {
        let create_options = if folder { CreateOptions::FILE_DIRECTORY_FILE } else { CreateOptions::empty() };
        self.ask(RdpdrServerMessage::Create { device_id: self.device, path: path.into(), desired_access, create_disposition, create_options }).await
    }

    async fn close(&mut self, file_id: u32) -> Reply {
        self.ask(RdpdrServerMessage::Close { device_id: self.device, file_id }).await
    }

    async fn set(&mut self, file_id: u32, set_buffer: FileInformationClass) -> Reply {
        self.ask(RdpdrServerMessage::SetInformation { device_id: self.device, file_id, set_buffer }).await
    }

    async fn write(&mut self, file_id: u32, data: &[u8], offset: u64) -> Reply {
        self.ask(RdpdrServerMessage::Write { device_id: self.device, file_id, data: data.into(), offset }).await
    }

    async fn read(&mut self, file_id: u32, length: u32, offset: u64) -> Reply {
        self.ask(RdpdrServerMessage::Read { device_id: self.device, file_id, length, offset }).await
    }

    async fn run(&mut self) {
        let (read, write) = (DesiredAccess::GENERIC_READ, DesiredAccess::GENERIC_READ | DesiredAccess::GENERIC_WRITE);
        let device_id = self.device;
        let top = self.open("\\", read.clone(), CreateDisposition::FILE_OPEN, true).await.file;
        let volume = self.ask(RdpdrServerMessage::QueryVolumeInformation { device_id, file_id: top, fs_info_class: FileSystemInformationClassLevel::FILE_FS_VOLUME_INFORMATION }).await;
        let space = self.ask(RdpdrServerMessage::QueryVolumeInformation { device_id, file_id: top, fs_info_class: FileSystemInformationClassLevel::FILE_FS_SIZE_INFORMATION }).await;
        println!("drive {device_id} is {:?} free={}", volume.name.unwrap_or_default(), space.size > 0);
        let mut names = Vec::new();
        loop {
            let first = names.is_empty();
            let info_class = FileInformationClassLevel::FILE_BOTH_DIRECTORY_INFORMATION;
            let path = if first { "\\*" } else { "" };
            let next = self.ask(RdpdrServerMessage::QueryDirectory { device_id, file_id: top, info_class, path: path.into(), initial_query: first }).await;
            match next.name {
                Some(name) => names.push(name),
                None => break,
            }
        }
        names.sort();
        println!("drive {device_id} lists {names:?}");
        self.close(top).await;

        let hello = self.open("\\hello.txt", read.clone(), CreateDisposition::FILE_OPEN, false).await.file;
        let text = self.read(hello, 100, 0).await.data;
        println!("drive {device_id} reads {:?}", String::from_utf8_lossy(&text));
        self.close(hello).await;
        for path in ["\\..\\secret.txt", "\\hello.txt:stream", "\\missing.txt"] {
            println!("drive {device_id} opens {path} {:x}", self.open(path, read.clone(), CreateDisposition::FILE_OPEN, false).await.status);
        }

        let new = self.open("\\new.bin", write.clone(), CreateDisposition::FILE_CREATE, false).await;
        println!("drive {device_id} creates {:x}", new.status);
        if new.status != 0 {
            return;
        }
        // Large pieces, and enough of them that a lost or repeated one shows.
        const PIECE: usize = 500_000;
        let data: Vec<u8> = (0..PIECE * 6 + 1).map(|i| (i * 7 % 251) as u8).collect();
        let started = std::time::Instant::now();
        for (n, piece) in data.chunks(PIECE).enumerate() {
            self.write(new.file, piece, (n * PIECE) as u64).await;
        }
        let mut back = Vec::new();
        while back.len() < data.len() {
            let piece = self.read(new.file, PIECE as u32, back.len() as u64).await.data;
            if piece.is_empty() {
                break;
            }
            back.extend(piece);
        }
        println!("drive {device_id} large file same={} in {} ms", back == data, started.elapsed().as_millis());
        let to = FileRenameInformation { replace_if_exists: Boolean::False, file_name: "\\renamed.bin".into() };
        println!("drive {device_id} renames {:x}", self.set(new.file, FileInformationClass::Rename(to)).await.status);
        self.close(new.file).await;

        let folder = self.open("\\Made here", write.clone(), CreateDisposition::FILE_CREATE, true).await.file;
        self.close(folder).await;
        let old = self.open("\\old.txt", DesiredAccess::DELETE, CreateDisposition::FILE_OPEN, false).await.file;
        self.set(old, FileInformationClass::Disposition(FileDispositionInformation { delete_pending: 1 })).await;
        println!("drive {device_id} deletes {:x}", self.close(old).await.status);
    }
}

impl Remote {
    pub fn use_drives(&self) {
        let (tx, replies) = unbounded_channel();
        let ids = {
            let mut shared = self.drives.lock().unwrap();
            shared.replies = Some(tx);
            shared.ids.clone()
        };
        let mut script = Script { remote: self.clone(), replies, device: 0 };
        tokio::spawn(async move {
            for id in ids {
                script.device = id;
                script.run().await;
            }
            println!("drives done");
        });
    }
}
