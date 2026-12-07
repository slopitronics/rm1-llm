# Local Wikipedia (Kiwix) for rm1-llm

Plan C4 (`specs/plan.md`): an offline copy of Wikipedia that the model can look things up in,
served on the LAN from the dev machine (192.168.1.25). Never on the Spark (inference only), never
on the tablet. Nothing leaves the network once it's downloaded.

## What it is

- **Kiwix** is an offline reader made by a non-profit, mostly used to bring Wikipedia to places
  without internet. **openZIM** packs a whole Wikipedia snapshot into one `.zim` file: compressed
  article pages, images and a full-text search index.
- A `.zim` is data, not a program: it is opened and read, never run. Pages inside contain HTML and
  some JavaScript, which only matters if a browser opens them; rm1-llm only reads their text.
- **kiwix-serve** (from kiwix-tools) serves one or more `.zim` files over HTTP: a search request
  and article pages. It is a single static program; no Docker or root needed.

## Files

| Where | What |
|---|---|
| `/mnt/model-cache/wikipedia-kiwix/` | the `.zim` (ZFS share), its `.sha256`, `.verified` marker, `download.log` |
| `~/.local/opt/kiwix-tools_linux-x86_64-<version>/` | `kiwix-serve`, `kiwix-search`, `kiwix-manage` |
| `~/.config/systemd/user/kiwix-serve.service` | the service, made from `kiwix-serve.service` here |

## Which Wikipedia

From <https://download.kiwix.org/zim/wikipedia/> (English, as of 2026-12):

| File | Size | Contents |
|---|---|---|
| `wikipedia_en_all_maxi_2026-08.zim` | 119 GB | all articles, with images (**chosen**) |
| `wikipedia_en_all_nopic_2026-06.zim` | 49 GB | all articles, no images |
| `wikipedia_en_all_mini_2026-09.zim` | 13 GB | introductions only |

The model only reads text, so `nopic` would do for that; `maxi` keeps the option of showing
articles with their figures on the tablet. Topic subsets exist too (`wikipedia_en_physics_…`,
`…_mathematics_…`). New snapshots come out a few times a year.

## Install

    tools/kiwix/setup.sh --background     # tools + download, detached (≈ 7 h at ~5 MB/s)
    tail -f /mnt/model-cache/wikipedia-kiwix/download.log
    tools/kiwix/setup.sh --service        # once it's verified: install + start the service

Everything is checked: the `.zim` against Kiwix's SHA-256, and kiwix-tools against Kiwix's MD5
(the only checksum they publish for it; the archive is fetched from their master server, not a
mirror, over HTTPS). A failed check stops the script.

**Faster download:** `download.kiwix.org` hands out a mirror that may be slow. In this example the
default ran at ~5 MB/s while one mirror ran at 55–70 MB/s. List the mirrors and time each one:

    Z=https://download.kiwix.org/zim/wikipedia/wikipedia_en_all_maxi_2026-08.zim
    curl -sL $Z.meta4 | grep -o 'https://[^<]*\.zim'          # the mirrors
    curl -s -o /dev/null -m 10 -r 50000000000-60000000000 -w '%{speed_download}\n' <mirror url>

Then run `MIRROR=<mirror url without the file name> tools/kiwix/setup.sh`. The SHA-256 still comes
from Kiwix, so a mirror can't swap the file unnoticed. 2026-12-06 from home:
`https://ny.mirror.driftle.ss/kiwix/zim/wikipedia` was fastest; `dumps.wikimedia.org`,
`your.org`, `nluug.nl` and `dotsrc.org` ran at 5–11 MB/s.
`.torrent` links exist too (`<zim url>.torrent`). They would need a torrent client, and one fast
mirror is already about what the disks and network take.

Re-running `setup.sh` is safe: an interrupted download resumes (`curl -C -`) and finished steps
are skipped. To move to a newer snapshot:
`ZIM=wikipedia_en_all_maxi_2027-02 tools/kiwix/setup.sh --service`, then delete the old `.zim`.

The first download (2026-12-06) was started by hand with an equivalent script,
`/mnt/model-cache/wikipedia-kiwix/download.sh`; `setup.sh` picks up from the same file. After
27 GB at ~5 MB/s it was resumed from the fast mirror (`MIRROR=… ./download.sh`).

## Use

- Browser: <http://192.168.1.25:8090/>
- Search (what rm1-llm will use), XML results with titles and links:
  `http://192.168.1.25:8090/search?books.name=<book>&pattern=peterson+algorithm&format=xml`
- Article: `http://192.168.1.25:8090/content/<book>/Peterson%27s_algorithm`
- Books served: `http://192.168.1.25:8090/catalog/v2/entries` (`<book>` = the file name without `.zim`)

Tried 2026-12-06 with the small `wikipedia_en_ray-charles_nopic` sample: catalog, search and
articles work as above.

## Service

    systemctl --user status kiwix-serve
    systemctl --user restart kiwix-serve
    journalctl --user -u kiwix-serve -f

A user service (linger is on for `syd`, so it runs without a login). Flags: port 8090, all
addresses, `--blockexternal` (no following links out of Wikipedia).

## Safety notes

- Source: download.kiwix.org (Kiwix's own servers and mirror network), over HTTPS, checksums
  verified. These are the same files Wikipedia readers use worldwide.
- kiwix-serve listens on the LAN without a password: fine at home; don't forward the port to the
  internet.
