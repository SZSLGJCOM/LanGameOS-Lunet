#!/usr/bin/env python3
"""Run the pinned Source Reader delivery code against controlled COM endpoints."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile


def main():
    source = (Path(sys.argv[1]) / "dlls/mfreadwrite/reader.c").read_text()
    ranges = [
        ("static HRESULT source_reader_copy_sample_metadata(", "static HRESULT source_reader_queue_response("),
        ("struct video_surface\n{", "static struct stream_response *media_stream_pop_response("),
    ]
    with tempfile.TemporaryDirectory() as temporary:
        directory = Path(temporary)
        (directory / "reader-delivery.inc").write_text("".join(
            source[source.index(start):source.index(end, source.index(start))]
            for start, end in ranges
        ))
        binary = directory / "check-reader"
        subprocess.run([os.environ.get("HOST_CC", "cc"), "-std=c11", "-O2", "-I", str(directory),
                        str(Path(__file__).with_suffix(".c")), "-o", str(binary)], check=True)
        subprocess.run([str(binary)], check=True)


if __name__ == "__main__":
    main()
