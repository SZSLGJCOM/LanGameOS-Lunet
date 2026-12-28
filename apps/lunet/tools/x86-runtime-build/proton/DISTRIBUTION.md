# Lunet Wine and Proton Mobile

The standalone Wine component and the Steam tool use one ARM64 Wine build.
The Steam tool adds Valve's Python launcher, DXVK, VKD3D-Proton, ICU and Noto
fonts. The direct Wine launcher selects graphics components separately.
Each archive has an exact inventory in `lunet-manifest.json`.

## Source and changes

Keep `Lunet-Wine-Proton-Mobile-Sources.tar.zst` available beside both binaries
at the same download location. It includes upstream source, build scripts,
patches and license texts. The embedded `proton-inputs.sha256` identifies
the Wine and launcher inputs. The mobile manifest identifies the FEX,
DXVK and VKD3D-Proton builds and their patches.

* The Wine project authors own Wine under LGPL-2.1-or-later. Lunet builds
  Valve's Wine with changes to input, Wayland, media handling, mapped image
  reuse and scheduler behavior. The source archive includes the changes
  and exact build configuration. See `Wine/LICENSE` and `Wine/COPYING.LIB`.
* This software uses dynamically linked libraries from the FFmpeg project
  under LGPL-2.1-or-later and GStreamer with its plugins. The media recipe
  selects local playback codecs and disables FFmpeg network protocols.
  See [FFmpeg](https://ffmpeg.org/legal.html) and the accompanying FFmpeg,
  GStreamer, libtheora and libvpx notices.
* Valve's launcher and Windows Steam helper retain their BSD notices.
  Lunet changes prefix preparation, Steam integration, optional components
  and FEX cache selection. The Steam tool bundles a subset of Ubuntu's
  Python 3.12 standard library as bytecode. Python's license and third-party
  credits are in `python3.12-minimal/copyright`.
* FEX, DXVK, VKD3D-Proton and their dependencies retain their respective
  licenses under `mobile/`. Their build inputs are recorded separately.

The Lunet license applies to the project's original work. Each third-party
license continues to govern the corresponding code and applicable changes,
including rights to modify, relink, replace and debug LGPL components.
Use the supplied sources to build a local tool with modified libraries.

## Steam games

The Steam client, Steamworks SDK and Valve's `lsteamclient` bridge stay
outside both archives. For Steam sessions, the player's Steam client
provides its native ARM64 library and installs Proton 11.0 (ARM64), app
4628740. Lunet uses the matching bridge from that installation through
per-game links. Steam manages ownership, game downloads and updates.
Standalone Windows programs use the Wine component without a Steam account.
