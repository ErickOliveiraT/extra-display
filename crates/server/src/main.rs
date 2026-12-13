mod mutter;

use anyhow::{bail, Context, Result};
use protocol::{AuSplitter, Msg, MAX_FRAME, PORT};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio::sync::mpsc;

async fn read_msg(r: &mut (impl AsyncReadExt + Unpin)) -> Result<Msg> {
    let len = r.read_u32_le().await? as usize;
    if len == 0 || len > MAX_FRAME {
        bail!("frame inválido ({len} bytes)");
    }
    let mut buf = vec![0u8; len];
    r.read_exact(&mut buf).await?;
    Msg::decode(&buf).map_err(|e| anyhow::anyhow!("{e:?}"))
}

/// Mantém `adb reverse` ativo: refaz a cada poucos segundos e só imprime quando o estado muda,
/// assim o tablet pode ser plugado depois que o servidor iniciou.
async fn adb_watch() {
    let port = format!("tcp:{PORT}");
    let mut last: Option<bool> = None;
    loop {
        let p = port.clone();
        let ok = tokio::task::spawn_blocking(move || {
            std::process::Command::new("adb").args(["reverse", &p, &p]).output()
                .map(|o| o.status.success()).unwrap_or(false)
        }).await.unwrap_or(false);
        if last != Some(ok) {
            if ok { println!("usb: tablet conectado (adb reverse {port} ok)"); }
            else { println!("usb: nenhum tablet detectado (adb indisponível ou sem aparelho)"); }
            last = Some(ok);
        }
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    }
}

/// Erro especial: o usuário pediu para encerrar o servidor (SIGINT/SIGTERM).
#[derive(Debug)]
struct Shutdown;
impl std::fmt::Display for Shutdown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "encerrando") }
}
impl std::error::Error for Shutdown {}

async fn shutdown_signal() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("SIGTERM");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}

async fn session(sock: TcpStream) -> Result<()> {
    sock.set_nodelay(true)?;
    let (mut rd, mut wr) = sock.into_split();
    let Msg::Hello { width, height, refresh } = read_msg(&mut rd).await? else { bail!("esperava Hello") };
    println!("cliente: {width}x{height}@{refresh}");

    let mon = mutter::VirtualMonitor::create(width, height).await?;
    println!("monitor virtual criado (pipewire node {})", mon.node_id);
    let res = run(&mon, rd, &mut wr, width, height, refresh).await;
    mon.stop().await;
    println!("monitor virtual removido");
    res
}

/// Um `gst-launch-1.0` com seu leitor. `last` guarda (ms desde `t0`) da última saída recebida.
struct Gst {
    child: tokio::process::Child,
    reader: tokio::task::JoinHandle<()>,
    err: tokio::task::JoinHandle<String>,
    last: Arc<AtomicU64>,
}

impl Gst {
    fn spawn(pipeline: &str, tx: mpsc::Sender<Vec<u8>>, t0: Instant) -> Result<Self> {
        let mut child = Command::new("gst-launch-1.0")
            .args(pipeline.split_whitespace())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("falha ao iniciar gst-launch-1.0")?;
        let mut out = child.stdout.take().unwrap();
        let mut err = child.stderr.take().unwrap();
        let err = tokio::spawn(async move {
            let mut s = String::new();
            let _ = (&mut err).take(8192).read_to_string(&mut s).await;
            s
        });
        let last = Arc::new(AtomicU64::new(t0.elapsed().as_millis() as u64));
        let last2 = last.clone();
        let reader = tokio::spawn(async move {
            let mut split = AuSplitter::new();
            let mut buf = vec![0u8; 256 * 1024];
            let (mut bytes, mut aus, mut stat) = (0usize, 0usize, Instant::now());
            loop {
                let n = match out.read(&mut buf).await { Ok(0) | Err(_) => break, Ok(n) => n };
                last2.store(t0.elapsed().as_millis() as u64, Ordering::Relaxed);
                bytes += n;
                if stat.elapsed().as_secs() >= 2 {
                    println!("gst: {bytes} bytes, {aus} quadros em {:.1}s", stat.elapsed().as_secs_f32());
                    (bytes, aus, stat) = (0, 0, Instant::now());
                }
                for au in split.push(&buf[..n]) {
                    aus += 1;
                    let key = protocol::is_keyframe(&au);
                    let m = Msg::Video { pts_us: t0.elapsed().as_micros() as u64, key, data: au };
                    // se o cliente atrasar, descarta quadros não-chave em vez de acumular latência
                    if key { if tx.send(m.encode()).await.is_err() { return; } }
                    else if tx.try_send(m.encode()).is_err() { /* descartado */ }
                }
            }
        });
        Ok(Self { child, reader, err, last })
    }

    async fn stop(mut self) {
        self.reader.abort();
        let _ = self.child.kill().await;
        if let Ok(Ok(e)) = tokio::time::timeout(std::time::Duration::from_secs(1), self.err).await {
            if !e.trim().is_empty() { eprintln!("gst-launch stderr:\n{}", e.trim()); }
        }
    }
}

async fn run(
    mon: &mutter::VirtualMonitor,
    rd: impl AsyncReadExt + Unpin + Send + 'static,
    wr: &mut (impl AsyncWriteExt + Unpin),
    width: u32,
    height: u32,
    refresh: u32,
) -> Result<()> {
    wr.write_all(&Msg::Config { width, height }.encode()).await?;

    let fps = refresh.clamp(30, 60);
    let pipeline = format!(
        "pipewiresrc path={node} keepalive-time=33 do-timestamp=true always-copy=true ! \
         videoconvert ! video/x-raw,format=I420,width={width},height={height} ! \
         x264enc tune=zerolatency speed-preset=ultrafast bitrate=12000 vbv-buf-capacity=100 key-int-max={fps} bframes=0 aud=true byte-stream=true ! \
         video/x-h264,stream-format=byte-stream,profile=baseline ! fdsink fd=1 sync=false",
        node = mon.node_id
    );

    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(8);
    let t0 = Instant::now();
    let mut gst = Gst::spawn(&pipeline, tx.clone(), t0)?;

    // leitura do socket em task própria (read_msg não é seguro contra cancelamento no select!)
    let (mtx, mut mrx) = mpsc::channel::<Result<Msg>>(64);
    let net = tokio::spawn(async move {
        let mut rd = rd;
        loop {
            let m = read_msg(&mut rd).await;
            let fail = m.is_err();
            if mtx.send(m).await.is_err() || fail { break; }
        }
    });

    // O keepalive garante quadros constantes; sem saída por STALL => captura travou
    // (ex.: o Mutter reconfigurou os monitores) e reiniciamos só o gst-launch.
    const STALL_MS: u64 = 3000;
    let mut watchdog = tokio::time::interval(std::time::Duration::from_secs(1));
    let mut restarts = 0u32;
    let mut last_restart = Instant::now();

    let result = loop {
        tokio::select! {
            Some(frame) = rx.recv() => { if let Err(e) = wr.write_all(&frame).await { break Err(e.into()); } }
            Some(msg) = mrx.recv() => match msg {
                Ok(Msg::Touch { id, action, x, y, .. }) => { if let Err(e) = mon.touch(id, action, x, y).await { eprintln!("toque: {e}"); } }
                Ok(Msg::Ping(v)) => { if let Err(e) = wr.write_all(&Msg::Pong(v).encode()).await { break Err(e.into()); } }
                Ok(_) => {}
                Err(e) => break Err(e),
            },
            _ = watchdog.tick() => {
                let idle = (t0.elapsed().as_millis() as u64).saturating_sub(gst.last.load(Ordering::Relaxed));
                if idle > STALL_MS || gst.reader.is_finished() {
                    restarts += 1;
                    last_restart = Instant::now();
                    if restarts > 5 { break Err(anyhow::anyhow!("captura travou {restarts} vezes; desistindo")); }
                    eprintln!("sem vídeo há {idle} ms; reiniciando gst-launch ({restarts}/5)");
                    let old = std::mem::replace(&mut gst, match Gst::spawn(&pipeline, tx.clone(), t0) {
                        Ok(g) => g,
                        Err(e) => break Err(e),
                    });
                    old.stop().await;
                } else if restarts > 0 && last_restart.elapsed().as_secs() >= 30 { restarts = 0; }
            }
            _ = shutdown_signal() => break Err(Shutdown.into()),
            else => break Ok(()),
        }
    };
    net.abort();
    gst.stop().await;
    result
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let bind = args.iter().position(|a| a == "--bind").and_then(|i| args.get(i + 1)).map(String::as_str).unwrap_or("127.0.0.1");
    let listener = TcpListener::bind((bind, PORT)).await.with_context(|| format!("bind {bind}:{PORT}"))?;
    if !args.iter().any(|a| a == "--no-adb") { tokio::spawn(adb_watch()); }
    println!("aguardando cliente em {bind}:{PORT}");
    loop {
        let (sock, addr) = tokio::select! {
            r = listener.accept() => r?,
            _ = shutdown_signal() => { println!("servidor encerrado"); return Ok(()); }
        };
        println!("conexão de {addr}");
        // limita a recriação do monitor virtual: o Mutter/gnome-shell não aguenta add/remove em laço
        let started = Instant::now();
        if let Err(e) = session(sock).await {
            if e.downcast_ref::<Shutdown>().is_some() { println!("servidor encerrado"); return Ok(()); }
            eprintln!("sessão encerrada: {e:#}");
        }
        let min = std::time::Duration::from_secs(5);
        if started.elapsed() < min {
            eprintln!("sessão durou {:?}; aguardando antes de aceitar nova conexão", started.elapsed());
            tokio::select! {
                _ = tokio::time::sleep(min - started.elapsed()) => {}
                _ = shutdown_signal() => { println!("servidor encerrado"); return Ok(()); }
            }
        }
    }
}
