//! Guest-side audio exporter. The guest's ALSA `file` plugin (see `guest/asound.conf`) pipes raw
//! S16_LE PCM into this process. When `$LUNET_AUDIO_SOCK` is available, it streams into the host
//! multi-client mixer (eliminating cross-process SPSC contention between Steam UI and Wine/Proton
//! games); otherwise it falls back to `$LUNET_AUDIO_RING` directly.
//! Usage: `lunet-audio-export <guest-rate> <channels>`.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

#[cfg(unix)]
use lunet_audio_relay::mixer::AUDIO_SOCK_ENV;
use lunet_audio_relay::{GuestRelay, PcmFormat, export_s16le};
use lunet_ipc_ring::RingRegion;

fn run() -> Result<u64, String> {
    let mut args = std::env::args().skip(1);
    let mut number = |what: &str| -> Result<u32, String> {
        args.next()
            .ok_or_else(|| format!("missing {what}"))?
            .parse()
            .map_err(|_| format!("bad {what}"))
    };
    let guest_rate = number("guest rate")?;
    let channels = u16::try_from(number("channels")?).map_err(|_| "bad channels".to_owned())?;
    let env = |name: &str| std::env::var(name).map_err(|_| format!("{name} not set"));
    let device_rate: u32 = env("LUNET_AUDIO_RATE")?
        .parse()
        .map_err(|_| "bad LUNET_AUDIO_RATE".to_owned())?;
    let mut relay = GuestRelay::new(
        PcmFormat {
            sample_rate: guest_rate,
            channels,
        },
        device_rate,
    )
    .map_err(|e| format!("{e:?}"))?;

    #[cfg(unix)]
    if let Ok(sock_path) = std::env::var(AUDIO_SOCK_ENV)
        && !sock_path.is_empty()
        && let Ok(mut stream) = std::os::unix::net::UnixStream::connect(&sock_path)
    {
        return lunet_audio_relay::mixer::export_s16le_socket(
            &mut std::io::stdin().lock(),
            &mut stream,
            &mut relay,
        )
        .map_err(|e| format!("export socket: {e}"));
    }

    let ring = PathBuf::from(env("LUNET_AUDIO_RING")?);
    let producer = RingRegion::attach_file(&ring)
        .map_err(|e| format!("attach {}: {e:?}", ring.display()))?
        .into_producer();
    export_s16le(&mut std::io::stdin().lock(), &producer, &mut relay, || {
        std::thread::sleep(Duration::from_millis(2));
    })
    .map_err(|e| format!("export: {e}"))
}

fn main() -> ExitCode {
    match run() {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("lunet-audio-export: {e}");
            ExitCode::FAILURE
        }
    }
}
