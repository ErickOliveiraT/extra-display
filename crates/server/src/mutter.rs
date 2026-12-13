//! Monitor virtual + injeção de toque via GNOME Mutter (ScreenCast.RecordVirtual + RemoteDesktop).

use anyhow::{Context, Result};
use futures_util::StreamExt;
use std::collections::HashMap;
use zbus::zvariant::{OwnedObjectPath, Value};
use zbus::{Connection, Proxy};

const RD_BUS: &str = "org.gnome.Mutter.RemoteDesktop";
const SC_BUS: &str = "org.gnome.Mutter.ScreenCast";

pub struct VirtualMonitor {
    conn: Connection,
    rd_session: OwnedObjectPath,
    sc_session: OwnedObjectPath,
    stream_path: String,
    pub node_id: u32,
    pub width: u32,
    pub height: u32,
}

impl VirtualMonitor {
    /// Cria o monitor virtual `width`x`height`. O monitor existe enquanto a sessão estiver viva.
    pub async fn create(width: u32, height: u32) -> Result<Self> {
        let conn = Connection::session().await.context("sem D-Bus de sessão")?;

        let rd = Proxy::new(&conn, RD_BUS, "/org/gnome/Mutter/RemoteDesktop", "org.gnome.Mutter.RemoteDesktop").await?;
        let rd_session: OwnedObjectPath = rd.call("CreateSession", &()).await.context("RemoteDesktop.CreateSession")?;
        let rd_s = Proxy::new(&conn, RD_BUS, rd_session.as_ref(), "org.gnome.Mutter.RemoteDesktop.Session").await?;
        let session_id: String = rd_s.get_property("SessionId").await?;

        let sc = Proxy::new(&conn, SC_BUS, "/org/gnome/Mutter/ScreenCast", "org.gnome.Mutter.ScreenCast").await?;
        let mut props: HashMap<&str, Value> = HashMap::new();
        props.insert("remote-desktop-session-id", Value::from(session_id));
        let sc_session: OwnedObjectPath = sc.call("CreateSession", &(props,)).await.context("ScreenCast.CreateSession")?;
        let sc_s = Proxy::new(&conn, SC_BUS, sc_session.as_ref(), "org.gnome.Mutter.ScreenCast.Session").await?;

        let mut opts: HashMap<&str, Value> = HashMap::new();
        opts.insert("cursor-mode", Value::from(1u32)); // cursor embutido no vídeo
        let stream_path: OwnedObjectPath = sc_s.call("RecordVirtual", &(opts,)).await.context("RecordVirtual")?;
        let stream = Proxy::new(&conn, SC_BUS, stream_path.as_ref(), "org.gnome.Mutter.ScreenCast.Stream").await?;
        let mut added = stream.receive_signal("PipeWireStreamAdded").await?;

        rd_s.call::<_, _, ()>("Start", &()).await.context("RemoteDesktop.Start")?;

        let msg = tokio::time::timeout(std::time::Duration::from_secs(5), added.next())
            .await
            .context("timeout esperando PipeWireStreamAdded")?
            .context("stream D-Bus fechado")?;
        let node_id: u32 = msg.body().deserialize()?;

        Ok(Self { conn, rd_session, sc_session, stream_path: stream_path.to_string(), node_id, width, height })
    }

    async fn rd(&self) -> Result<Proxy<'_>> {
        Ok(Proxy::new(&self.conn, RD_BUS, self.rd_session.as_ref(), "org.gnome.Mutter.RemoteDesktop.Session").await?)
    }

    pub async fn touch(&self, slot: u32, action: u8, x: f32, y: f32) -> Result<()> {
        let rd = self.rd().await?;
        let (px, py) = (x.clamp(0.0, 1.0) as f64 * self.width as f64, y.clamp(0.0, 1.0) as f64 * self.height as f64);
        let stream = self.stream_path.as_str();
        match action {
            protocol::TOUCH_DOWN => rd.call::<_, _, ()>("NotifyTouchDown", &(stream, slot, px, py)).await?,
            protocol::TOUCH_MOVE => rd.call::<_, _, ()>("NotifyTouchMotion", &(stream, slot, px, py)).await?,
            _ => rd.call::<_, _, ()>("NotifyTouchUp", &(slot,)).await?,
        }
        Ok(())
    }

    /// Encerra a sessão; o Mutter remove o monitor virtual.
    pub async fn stop(&self) {
        if let Ok(sc) = Proxy::new(&self.conn, SC_BUS, self.sc_session.as_ref(), "org.gnome.Mutter.ScreenCast.Session").await {
            let _ = sc.call::<_, _, ()>("Stop", &()).await;
        }
        if let Ok(rd) = self.rd().await {
            let _ = rd.call::<_, _, ()>("Stop", &()).await;
        }
    }
}
