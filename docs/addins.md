# Add-ins

An add-in is a tool someone else makes that TuraWord hands work to. It might be a translator, a grammar checker,
a picture library, a handwriting reader, or a set of extra commands. TuraWord does none of that work itself. It
sends the add-in some text or a request and puts the answer in the document.

Add-ins run only in the desktop app and `wordcraft-cli`. In the browser, every add-in command says add-ins aren't
available.

- **Get Add-ins** (Insert › Add-ins) opens the Add-ins dialog. It lists the add-ins on your own store and installs
  them. A store is a folder of files on your own web server (see [Hosting a store](#hosting-a-store)). There is no
  TuraWord store.
- **My Add-ins** shows what is installed and removes add-ins. It can also install an add-in from a folder, an
  `addin.json`, a `.zip` or an `https://` address.
- **Translate** (Review › Language) translates the selection with the first installed `translate` add-in.
- **Online Pictures** (Insert › Illustrations) searches the first installed `pictures` add-in.
- **Check with Add-ins** (Review › Proofing) lists what the installed `proofing` add-ins found.
- A `handwriting` add-in reads drawn math for Ink Equation (Insert › Equation), through the engine's
  `wordcraft_engine::addins::call_capability`.
- A `speech` add-in transcribes recordings for **Dictate** (Home › Voice) when TuraWord's own speech model isn't downloaded,
  or when a script asks for it (`tools.dictate {"engine": "addin"}`).

Before TuraWord installs an add-in, it shows the add-in's name, version and publisher. It also warns that **an
add-in runs code on this computer with your permissions**. Install add-ins only from publishers you trust.

## Where add-ins live

Each add-in is a folder named after its id, inside the `add-ins/` folder of the settings folder:

| System  | Folder                                               |
|---------|------------------------------------------------------|
| macOS   | `~/Library/Application Support/TuraWord/add-ins/`   |
| Windows | `%APPDATA%\TuraWord\add-ins\`                       |
| Linux   | `$XDG_CONFIG_HOME/wordcraft/add-ins/` (or `~/.config/wordcraft/add-ins/`) |

`WORDCRAFT_PROFILE_DIR` moves the whole settings folder, so it moves this folder too.

## The manifest: `addin.json`

```json
{
  "id": "example.reverse",
  "name": "Reverse",
  "version": "1.0.0",
  "publisher": "Example Co",
  "description": "Translates text by writing it backwards.",
  "capabilities": ["translate"],
  "run": { "program": "python3", "args": ["reverse.py"] },
  "timeout": 30
}
```

| Field | Required | What it is |
|---|---|---|
| `id` | yes | 1–64 characters: `a-z`, `0-9`, `.`, `-`, `_`. It doesn't start with `.`. It is also the add-in's folder name. |
| `name` | yes | At most 100 characters. |
| `version`, `publisher` | no | At most 32 and 100 characters. The confirmation shows both. |
| `description` | no | At most 2000 characters. |
| `capabilities` | yes | One or more of `translate`, `proofing`, `pictures`, `handwriting`, `commands`, `speech`. TuraWord leaves out names it doesn't know. A manifest with no known capability is refused. |
| `run` | one of `run` and `endpoint` | `program`: a path inside the add-in's folder (`bin/checker`), or a program name found on `PATH` (`python3`). `args`: at most 32 arguments. The program starts in the add-in's folder, so arguments can name its files. Absolute paths and `..` are refused. |
| `endpoint` | one of `run` and `endpoint` | An `https://` address. `http://` is allowed only to this computer (`localhost`, `127.0.0.1`, `[::1]`), for testing. |
| `commands` | with `commands` | At most 50 items, each `{"id": "...", "label": "..."}`. |
| `timeout` | no | How long one request may take, in seconds. The default is 30 and the most is 120. |

Limits for installing: the manifest is at most 64 KB. An add-in has at most 2000 files and 256 MB in all. One file is
at most 64 MB, and folders nest at most 16 deep. A download is at most 128 MB. Links (symlinks) are refused. A program
named in `run` must exist when the add-in is installed. If it is inside the add-in's folder, it is made runnable.

## The protocol

Each request is one JSON object:

```json
{"id": 7, "method": "translate", "params": {"text": "Hello", "to": "fr"}}
```

The add-in answers with the same `id` and either a `result` or an `error`:

```json
{"id": 7, "result": {"text": "Bonjour"}}
{"id": 7, "error": "this language isn't supported"}
```

TuraWord shows the `error` text to the person, so make it a sentence they can act on.

**A program** reads requests from stdin, one per line, and writes answers to stdout, one per line. TuraWord
starts it on first use and keeps it running. Requests to one add-in are sent one at a time. Lines on stdout that
aren't the answer are skipped, such as log output or answers with other ids. A program that doesn't answer in time
is stopped. So is one that writes more than 64 MB in one line or exits. The next request starts it again. stderr is
discarded.

**An endpoint** receives each request as an HTTP `POST` with `Content-Type: application/json`. It answers in the
response body in the same form. It may ignore `id`. Answers over 64 MB are refused.

### `translate`

| | Shape |
|---|---|
| method | `translate` |
| params | `{"text": string, "to": language tag, "from": language tag or null}` |
| result | `{"text": translated string, "from"?: the language it detected}` |

Tags are BCP 47 (`fr`, `pt-BR`, `zh-Hans`). The text is at most 1 MB, and so is the answer.

### `proofing`

| | Shape |
|---|---|
| method | `check` |
| params | `{"paragraphs": [string, …], "language": tag}`, every body paragraph in order |
| result | `{"issues": [{"paragraph": n, "start": n, "end": n, "message": string, "suggestions"?: [string], "kind"?: string}]}` |

`paragraph` is an index into `paragraphs`. `start` and `end` count **characters** (Unicode scalar values) in that
paragraph, end exclusive. TuraWord drops issues that fall outside their paragraph. It keeps at most 1000 issues and 8
suggestions for each. `kind` is shown as given: `grammar`, `spelling`, `style`, and so on. When the person picks
Change, TuraWord first checks that the text is still what was checked.

### `pictures`

| | Shape |
|---|---|
| method | `search` |
| params | `{"query": string, "max": n}` |
| result | `{"results": [{"title": string, "thumbnail"?: url, "thumbnailData"?: base64, "url"?: url, "data"?: base64, "width"?: n, "height"?: n, "credit"?: string}]}` |

Each result needs the full picture as `url` or `data`. A result without either is dropped. The thumbnail comes from
`thumbnailData`, then `thumbnail`, then the full picture. Pictures are at most 40 MB, and TuraWord keeps at most 60
results. The picture goes in with `title` as its alt text. `credit` is shown beside it in the list.

### `handwriting`

| | Shape |
|---|---|
| method | `recognize` |
| params | `{"strokes": [[[x, y], …], …], "width"?: n, "height"?: n}`, each stroke a list of points in drawing order |
| result | `{"text": linear-format math, "alternatives"?: [string]}` |

Ink Equation puts `text` in as an equation, written in the linear format that equations are typed in
(`x^2+\sqrt(y)`).

### `speech`

| | Shape |
|---|---|
| method | `transcribe` |
| params | `{"audio": base64 WAV, "sampleRate": n, "language": language tag}` |
| result | `{"text": what was said}` |

`audio` is a whole WAV file: a plain 44-byte header, then 16-bit PCM samples, one channel, at `sampleRate` (8000 to
96000). TuraWord checks the recording and mixes stereo down to one channel before it sends it. A recording is at most
32 MB. `language` is the editing language (`en-US` when there is none), or what a script gave. TuraWord trims the
text and types it at the caret, so one Undo takes it out. It puts a space before it when the caret follows a word.
An empty answer says the add-in heard no speech. The text is at most 1 MB. A long recording can take a while: set
`timeout` (at most 120 seconds).

Dictate has a recogniser of its own: OpenAI's Whisper, run on this computer (crates/speech), once its model has been
downloaded (the Dictate pane, or `tools.speechModel {"action": "download", "accept": true}`). When the model is there,
recordings go to it and not to an add-in, unless `tools.dictate` is given `"engine": "addin"` or an `addin` id. Live
dictation from the microphone always uses the built-in recogniser: an add-in is sent recordings only, never live
audio.

### `commands`

| | Shape |
|---|---|
| method | `command` |
| params | `{"command": the command's id, "text": the selected text}` |
| result | `{"text"?: string, "message"?: string}` |

A `text` answer replaces the selection (or goes in at the caret). A `message` answer shows in the status bar.

## Commands for scripts and agents

Every add-in feature is also an engine command. They work in `wordcraft-cli run`, the control channel and the MCP
server:

| Command | Params | Does |
|---|---|---|
| `addins.list` | `{}` | The installed add-ins and their folder. |
| `addins.get` | `{"store"?: url}` | The store's listing, from the Store address preference unless `store` is given. `{"open": true}` opens the dialog instead. |
| `addins.storeUrl` | `{"url": url}` | Sets the Store address preference. An empty `url` clears it. |
| `addins.install` | `{"path"}` or `{"url"}` or `{"id"}` (an id in the store), with `"confirm": true` | Without `confirm`, it only describes the add-in and returns the confirmation text. |
| `addins.remove` | `{"id"}` | Removes an installed add-in. |
| `addins.run` | `{"addin", "command"}` | Runs a `commands` add-in's command on the selection. |
| `review.translate` | `{"to", "from"?, "text"?, "insert"?, "addin"?}` | Returns the translation. With `insert`, it replaces the selection. |
| `insert.onlinePicture` | `{"query"}`, then `{"result"}` | Searches, then inserts one result. |
| `review.addinCheck` | `{"addin"?}` | Returns every proofing add-in's issues, with document positions. |
| `review.addinFix` | `{"start", "end", "text", "replacement"}` | Applies one suggestion. |
| `tools.dictate` | `{"audio": base64 WAV}` or `{"path": ".wav file"}`, `"engine"?: "builtin"\|"addin"`, `"language"?` (a tag or `auto`), `"addin"?` | Transcribes the recording with TuraWord's own recogniser when its model is downloaded, else with a `speech` add-in, and types the text at the caret. `{"text"}` types a transcript as given. With none of them the window opens the Dictate pane beside the page (or stops listening). |
| `tools.speechModel` | `{"action": "status"\|"download"\|"remove", "model"?: "base"\|"tiny"\|"small", "accept"?: true}` | The built-in recogniser's model: its state, size, source and licence; download (needs `accept`) or remove it. |

An agent limited to its folders (`wordcraft-cli mcp --automation-read-root … --automation-write-root …`) can use
add-ins. It can't install or remove them.

## Hosting a store

A store is two kinds of file on any static web server: an `index.json` and the add-ins' zips or manifests. Use
nginx, Apache, Caddy, a storage bucket with a web address, or GitHub Pages. Nothing runs on the server.

```
https://addins.example.org/store/
├── index.json
├── reverse-1.0.0.zip
└── grammar.json
```

`index.json` is a list (or `{"addins": [...]}`):

```json
[
  {
    "id": "example.reverse",
    "name": "Reverse",
    "publisher": "Example Co",
    "description": "Translates text by writing it backwards.",
    "version": "1.0.0",
    "download": "reverse-1.0.0.zip"
  },
  {
    "id": "example.grammar",
    "name": "House Grammar",
    "publisher": "Example Co",
    "description": "Our own grammar checker, on our server.",
    "version": "2.1",
    "download": "grammar.json"
  }
]
```

`download` is relative to the store's address, or a full `https://` address. A zip has its `addin.json` at the top,
or in its one top folder. A bare manifest suits an `endpoint` add-in, or a program already installed on everyone's
computer.

In TuraWord, open Insert › Get Add-ins and type the store's address (`https://addins.example.org/store`). Then pick
Use This Store. The address is saved as a preference. TuraWord fetches `<address>/index.json`.

The store must be served over HTTPS. Plain `http://` works only to this computer, for testing. To try a store
locally:

```sh
cd store && python3 -m http.server 8000
# then use the store address http://127.0.0.1:8000
```

## A minimal add-in

This `translate` add-in "translates" by writing the text backwards. It is a Python script and needs Python 3 on the
computer. On Windows, change `python3` to `python` or `py`.

`reverse/addin.json`:

```json
{
  "id": "example.reverse",
  "name": "Reverse",
  "version": "1.0.0",
  "publisher": "Example Co",
  "description": "Writes the selected text backwards.",
  "capabilities": ["translate"],
  "run": { "program": "python3", "args": ["reverse.py"] }
}
```

`reverse/reverse.py`:

```python
import json
import sys

for line in sys.stdin:
    try:
        request = json.loads(line)
    except ValueError:
        continue
    answer = {"id": request.get("id")}
    if request.get("method") == "translate":
        answer["result"] = {"text": request["params"]["text"][::-1]}
    else:
        answer["error"] = "Reverse only translates."
    print(json.dumps(answer), flush=True)
```

To install it, give its folder in My Add-ins, or run `wordcraft-cli run` with
`addins.install {"path": "reverse", "confirm": true}`. To put it on a store, zip the folder
(`zip -r reverse-1.0.0.zip reverse`) and add an entry to `index.json`.

The same add-in as an endpoint is a web service that answers the POST:

```python
from http.server import BaseHTTPRequestHandler, HTTPServer
import json

class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        body = json.dumps({"id": request["id"], "result": {"text": request["params"]["text"][::-1]}}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

HTTPServer(("127.0.0.1", 8001), Handler).serve_forever()
```

with `"endpoint": "http://127.0.0.1:8001/"` in its manifest. A real service must use HTTPS.

## What isn't there yet

- There is no sandbox. An add-in's program runs with your permissions, as any program you start does.
- TuraWord doesn't check signatures on downloads. Trust comes from the store's HTTPS address and the publisher
  you were shown.
- Proofing add-ins' issues are in their own list (Review › Proofing › Check with Add-ins). They aren't underlined
  as you type, and they aren't in the Editor pane.
- Only the body is checked: not headers, footers, notes, comments or text boxes.
- `commands` add-ins run through `addins.run`. Their commands don't get ribbon buttons yet.
- A speech add-in is sent recordings only: live dictation from the microphone uses TuraWord's own recogniser. The
  operating system's own speech service (on macOS, SFSpeechRecognizer) isn't used.
- When several add-ins share a capability, Translate and Online Pictures use the first one by name. Scripts can
  choose one with `addin`.
