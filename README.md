# Extra Display

Use um tablet Android como monitor extra do seu PC Linux (GNOME/Wayland), via cabo USB.

O servidor cria um monitor virtual no GNOME Mutter, codifica a tela em H.264 com GStreamer e envia ao app Android, que decodifica com `MediaCodec` e devolve os toques do tablet como entrada no desktop.

```
┌─────────────── PC (GNOME) ───────────────┐          ┌──── Tablet ────┐
│ Mutter ScreenCast (monitor virtual)      │          │                │
│   → PipeWire → gst-launch (H.264)        │  TCP     │ MediaCodec     │
│   → servidor Rust ───────────────────────┼─ 38500 ──┼→ SurfaceView   │
│ Mutter RemoteDesktop ←── toques ─────────┼─ (adb    ┼─ toques        │
└──────────────────────────────────────────┘ reverse) └────────────────┘
```

## Estrutura

| Caminho | Conteúdo |
|---|---|
| `crates/protocol` | Protocolo de fio compartilhado (mensagens `Hello`, `Config`, `Video`, `Touch`, `Ping`/`Pong`) |
| `crates/server` | Servidor Rust: monitor virtual via D-Bus (`mutter.rs`), pipeline GStreamer, `adb reverse` automático |
| `gui/` | Janela GTK4/libadwaita para iniciar/parar o servidor e ver o estado, mais instalador e atalho `.desktop` |
| `android/` | App Android (Kotlin, minSdk 26): decodifica o vídeo e envia toques |

## Requisitos

**PC**
- GNOME no Wayland (usa `org.gnome.Mutter.ScreenCast` e `RemoteDesktop`)
- Rust (cargo)
- GStreamer com `gst-launch-1.0`, plugins PipeWire e um encoder H.264
- `adb` (android-tools)
- Para a GUI: Python 3, PyGObject, GTK 4 e libadwaita

**Tablet**
- Android 8.0+ (API 26) com depuração USB ativada

## Instalação

### Servidor e GUI

```sh
gui/install.sh
```

Compila em release e instala em `~/.local/bin` (`extra-display-server` e `extra-display-gui`), além do atalho no menu de aplicativos. Depois, abra **Extra Display**.

Para rodar só o servidor, sem GUI:

```sh
cargo run --release -p server
```

Opções:

- `--bind <endereço>`: endereço de escuta (padrão `127.0.0.1`)
- `--no-adb`: não gerencia o `adb reverse`

### App Android

```sh
cd android
./gradlew assembleDebug
adb install app/build/outputs/apk/debug/app-debug.apk
```

## Uso

1. Conecte o tablet por USB e autorize a depuração.
2. Inicie o servidor. Ele refaz `adb reverse tcp:38500 tcp:38500` a cada poucos segundos, então o tablet pode ser plugado depois.
3. Abra o app no tablet. Ele envia sua resolução, o servidor cria um monitor virtual do mesmo tamanho e começa a transmitir.
4. Ao fechar o app, o monitor virtual é removido.

O monitor extra aparece em **Configurações → Monitores** do GNOME, onde você pode posicioná-lo.

## Protocolo

Quadros no formato `[len u32 LE][tipo u8][corpo]`, inteiros em little-endian, porta TCP `38500`. Veja `crates/protocol/src/lib.rs`.
