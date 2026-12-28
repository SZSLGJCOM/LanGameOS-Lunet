# Loopback tests for interrupted downloads

Run from the repository root with Python 3.10+, JDK 17+ on PATH and the Gradle
distribution already installed by the Lunet wrapper.

```sh
python -B scripts/lunet-perf/weak_network.py --rounds 10 --output weak-network.json
```

The output file must be new. Its parent must be writable and have space for
the temporary test files (about 6 MiB per round plus compiler output). If the
wrapper cache is unavailable, pass `--gradle-home /path/to/gradle-9.8.2` for the
same installed distribution. The runner invokes its Kotlin compiler directly,
with two JVM processors and a 384 MiB heap limit. It does not start Gradle,
download dependencies, contact public mirrors, or change system network settings.

Two HTTP listeners use OS-assigned ports on `127.0.0.1`. The JVM test client
limits connections and redirect targets to those ports and disables proxy use.
The addresses are test inputs to the production transfer API. App URL trust,
signatures and Android package installation are separate checks.

## What runs

The test compiles the unchanged JVM-compatible Lunet sources with
[WeakNetworkProbe.kt](WeakNetworkProbe.kt). [UpdateTransfer](../../apps/lunet/app/src/main/java/com/langame/lunet/UpdateTransfer.kt)
handles redirects through `ComponentDownload`, mirror selection after failure,
restarting or appending, and SHA-256 checks. The volume cases use the actual
`ComponentDownload`, `DownloadRetry` and `ComponentVolume` methods. They supply the
expected `append` or `restart` decision at the boundary with Rust. They do not
exercise JNI, the Android service, the full component transaction or its retry timer.

The generated object has 512 KiB of deterministic data. The primary server can
advertise the full length and close the TCP connection after 128 KiB. Each run
checks the actual request sequence, response status, `Range` and final file
contents. One unmeasured clean request warms up the JVM.

| Scenario | Required behavior |
| --- | --- |
| `clean`, `paced` | Receive the same object in one request. Pacing adds a 5 ms sleep between 8 KiB writes. |
| `busy` | The first endpoint returns 503. The mirror completes the file. |
| `resume`, `redirect_resume` | The mirror receives `bytes=131072-`, including after a 307 redirect. The two sources send 512 KiB in total. |
| `restart` | The mirror ignores Range and sends HTTP 200. Replace the partial file. Total body size is 640 KiB. |
| `bad_range` | The mirror misreports the offset by one. Fail and preserve the valid 128 KiB prefix. |
| `cancel_resume` | Cancel from progress, retain partial data, and resume at the on-disk offset through a new transfer. |
| `corrupt_primary`, `bad_digest` | Discard wrong bytes. Retry the mirror at zero. If both digests fail, leave no complete file. |
| `corrupt_resume` | The primary corrupts the first byte and drops the connection at 128 KiB. Resume from the mirror with HTTP 206. Reject the combined digest and retry that mirror exactly once without Range. Verify all 512 KiB. Total body size is 1 MiB. |
| `volume_resume`, `volume_restart` | Preload the first 256 KiB volume. Resume or restart the interrupted second volume without losing the first. |

## Reading the report

A successful run exits zero and writes the JSON report after checking all
scenarios. `rejected` marks a test that deliberately supplied invalid data and
verified the expected refusal. `samples[].elapsed_ns` uses the client monotonic
clock. It spans transfer, verification and any mirror switch. The cancellation
case includes the new transfer. The volume cases include initial staging and
synchronization. `body_bytes` counts HTTP response bodies written by the
servers, excluding headers. When a client aborts, the socket can buffer more
bytes than the client saves. Inspect `final_bytes` and the following request's
`range` as well.

Compare runs using the same object hash, JVM, source digests, pacing and
round count. These tests cover download recovery only. Streaming loss,
reordering, keyframe requests, real Wi-Fi handoff and decoder recovery require
separate measurements.
