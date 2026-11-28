"""`python -m klang` runs klang-server; `python -m klang ytdlp` the yt-dlp worker."""

import sys

if len(sys.argv) > 1 and sys.argv[1] == "ytdlp":
    from .ytdlp_worker import main
else:
    from .server import main

main()
