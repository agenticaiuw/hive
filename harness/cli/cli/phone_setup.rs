//! Background macOS USB iPhone Remote Pairing bootstrap and relay provisioning.
use idevice::{
    core_device_proxy::CoreDeviceProxy,
    remote_pairing::{RemotePairingClient, RpPairingFile},
    rsd::RsdHandshake,
    services::{afc::{opcode::AfcFopenMode, AfcClient}, house_arrest::HouseArrestClient},
    usbmuxd::{Connection, UsbmuxdAddr, UsbmuxdConnection, UsbmuxdDevice},
    IdeviceService, RemoteXpcClient,
};
use std::{collections::{HashMap, HashSet}, io::Read, time::Duration};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const DOCS: &str = "/Documents";

pub fn start(c: &hive_protocol::Conf) {
    let (server, token, host) = (c.server.clone(), c.token.clone(), format!("Hive-{}", c.id));
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return; };
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(15)).build();
        let (mut complete, mut pending, mut said) = (HashSet::new(), HashMap::<String, Vec<u8>>::new(), HashMap::<String, String>::new());
        let mut say = |dev: &str, why: String| {
            if said.get(dev) != Some(&why) { eprintln!("iPhone setup: {why}"); said.insert(dev.into(), why); }
        };
        loop {
            match rt.block_on(async { tokio::time::timeout(Duration::from_secs(5), devices()).await }) {
                Ok(Err(e)) => say("", format!("couldn't list USB iPhones: {e}")),
                Err(_) => say("", "listing USB iPhones timed out".into()),
                Ok(Ok(found)) => {
                    say("", format!("{} iPhone(s) plugged in", found.len()));
                    complete.retain(|id| found.contains(id));
                    for dev in found {
                        if complete.contains(&dev) { continue; }
                        let url = format!("{server}/api/phone/bootstrap/{dev}");
                        let auth = format!("Bearer {token}");
                        let cloud = match agent.get(&url).set("Authorization", &auth).call() {
                            Ok(r) => {
                                let mut b = vec![];
                                if r.into_reader().take(16385).read_to_end(&mut b).is_err() || b.len() > 16384 {
                                    say(&dev, "saved pairing unreadable".into());
                                    continue;
                                }
                                Some(b)
                            }
                            Err(ureq::Error::Status(404, _)) => None,
                            Err(e) => { say(&dev, format!("couldn't ask Hive Server for pairing: {e}")); continue; }
                        };
                        let cred = match cloud.or_else(|| pending.get(&dev).cloned()) {
                            Some(b) => b,
                            None => match rt.block_on(async {
                                tokio::time::timeout(Duration::from_secs(90), async {
                                    match installed_identity(&dev).await? {
                                        Some(b) => Ok(b),
                                        None => create_identity(&dev, &host).await,
                                    }
                                }).await
                            }) {
                                Ok(Ok(b)) => { pending.insert(dev.clone(), b.clone()); b }
                                Ok(Err(e)) => { say(&dev, format!("couldn't pair with iPhone: {e} (unlock and tap Trust)")); continue; }
                                Err(_) => { say(&dev, "pairing timed out (unlock and tap Trust)".into()); continue; }
                            },
                        };
                        let relay = match agent.post(&url).set("Authorization", &auth).set("Content-Type", "application/x-plist").send_bytes(&cred).map(|r| r.into_string()) {
                            Ok(Ok(s)) => s,
                            Ok(Err(e)) => { say(&dev, format!("unreadable server reply: {e}")); continue; }
                            Err(e) => { say(&dev, format!("couldn't save pairing on server: {e}")); continue; }
                        };
                        match rt.block_on(async { tokio::time::timeout(Duration::from_secs(30), install(&dev, &cred, relay.as_bytes())).await }) {
                            Ok(Ok(())) => { say(&dev, "done: phone control ready".into()); complete.insert(dev.clone()); pending.remove(&dev); }
                            Ok(Err(e)) => say(&dev, format!("couldn't write pairing into Hive on iPhone: {e}")),
                            Err(_) => say(&dev, "writing pairing to iPhone timed out".into()),
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(5));
        }
    });
}

async fn usb_devices() -> Result<Vec<UsbmuxdDevice>> {
    Ok(UsbmuxdConnection::default().await?.get_devices().await?.into_iter().filter(|d| d.connection_type == Connection::Usb).collect())
}
async fn devices() -> Result<Vec<String>> { Ok(usb_devices().await?.into_iter().map(|d| d.udid).collect()) }
async fn device(udid: &str) -> Result<UsbmuxdDevice> {
    Ok(usb_devices().await?.into_iter().find(|d| d.udid == udid).ok_or("iPhone unplugged")?)
}
async fn documents(udid: &str) -> Result<AfcClient> {
    let p = device(udid).await?.to_provider(UsbmuxdAddr::default(), "Hive");
    Ok(HouseArrestClient::connect(&p).await?.vend_container("app.hive.xctrunner").await?)
}
async fn installed_identity(udid: &str) -> Result<Option<Vec<u8>>> {
    let mut docs = documents(udid).await?;
    if !docs.list_dir(DOCS).await?.iter().any(|n| n == "developer-pairing.plist") { return Ok(None); }
    let mut f = docs.open(format!("{DOCS}/developer-pairing.plist"), AfcFopenMode::RdOnly).await?;
    let bytes = f.read_entire().await?;
    f.close().await?;
    RpPairingFile::from_bytes(&bytes)?;
    Ok(Some(bytes))
}
async fn create_identity(udid: &str, host: &str) -> Result<Vec<u8>> {
    let p = device(udid).await?.to_provider(UsbmuxdAddr::default(), "Hive");
    let proxy = CoreDeviceProxy::connect(&p).await?;
    let port = proxy.tunnel_info().server_rsd_port;
    let mut adapter = proxy.create_software_tunnel()?.to_async_handle();
    let hs = RsdHandshake::new(adapter.connect(port).await?).await?;
    let svc = hs.services.get("com.apple.internal.dt.coredevice.untrusted.tunnelservice").ok_or("no tunnel service")?;
    let mut conn = RemoteXpcClient::new(adapter.connect(svc.port).await?).await?;
    conn.do_handshake().await?;
    conn.recv_root().await?;
    let (mut pairing, mut id) = (RemotePairingClient::new(conn, host), RpPairingFile::generate(host));
    pairing.connect(&mut id, async || "000000".to_string()).await?;
    Ok(id.to_bytes())
}
async fn install(udid: &str, identity: &[u8], relay: &[u8]) -> Result<()> {
    let expected = RpPairingFile::from_bytes(identity)?;
    if let Some(existing) = installed_identity(udid).await? {
        if RpPairingFile::from_bytes(&existing)?.public_key_bytes() != expected.public_key_bytes() {
            return Err("a different identity is installed".into());
        }
    }
    let mut docs = documents(udid).await?;
    for (name, bytes) in [("developer-pairing.plist", identity), ("phone-relay.json", relay)] {
        let tmp = format!("{DOCS}/.{name}.hive-setup");
        let mut f = docs.open(&tmp, AfcFopenMode::WrOnly).await?;
        f.write_entire(bytes).await?;
        f.close().await?;
        docs.rename(&tmp, &format!("{DOCS}/{name}")).await?;
    }
    Ok(())
}
