# TuraWord: where to find the new features

This guide covers the features added in December 2026. For each one it says where it is in the ribbon, what to set up first, and what it doesn't do yet. Menu paths are written as Tab › Group › Button.

## 1. Settings you may need first

| What | Where | When you need it |
|---|---|---|
| Screen recording permission (macOS) | System Settings › Privacy & Security › Screen & System Audio Recording: turn on TuraWord, then restart TuraWord | Before the first Screenshot |
| Add-in store address | Insert › Add-ins › Get Add-ins: type the address of your store, then pick Use This Store | Before installing add-ins from your server |
| Installed add-ins folder | macOS: ~/Library/Application Support/TuraWord/add-ins/. Windows: %APPDATA%\TuraWord\add-ins\. Linux: ~/.config/wordcraft/add-ins/ | To see or copy add-ins by hand |
| Your user name (used by Block Authors) | File › Options › General › User name | Before blocking paragraphs |
| Interface unit (inches or centimetres) | File › Options › Advanced › Measurement units | Envelope and label sizes use it |

## 2. Add-ins: Translate, grammar checkers, pictures, handwriting

TuraWord can hand work to add-ins: small programs, or web services on your own server. There is no TuraWord store. The store is a folder on your own web server.

| Feature | Where | Needs |
|---|---|---|
| Get Add-ins | Insert › Add-ins › Get Add-ins | A store address (section 1) |
| My Add-ins (installed list, Remove, install from a folder, zip or address) | Insert › Add-ins › My Add-ins | Nothing |
| Translate | Review › Language › Translate | A translate add-in |
| Grammar check, as Grammarly does | Review › Proofing › Check with Add-ins | A proofing add-in |
| Online Pictures | Insert › Illustrations › Online Pictures | A pictures add-in |
| Handwriting for Ink Equation | Used by Insert › Equation › Ink Equation | A handwriting add-in |
| Speech for Dictate | Used by Home › Voice › Dictate, for recordings | A speech add-in (only when TuraWord's own speech model isn't downloaded) |

How to set up your own store:

1. Put index.json and the add-in zip files in one folder on any web server that serves HTTPS (nginx, Apache, Caddy, a storage bucket).
2. In TuraWord open Insert › Add-ins › Get Add-ins, type the folder's address and pick Use This Store.
3. Pick an add-in and Install. TuraWord shows the publisher and warns that the add-in runs code on this computer.

The file formats and a small example add-in are in docs/addins.md. Plain http works only to this computer (127.0.0.1), for testing.

Proofing add-ins also check as you type: about 2 seconds after you stop typing, the changed paragraphs (body, headers, footers, footnotes, endnotes and text boxes) go to them in the background. What they find is underlined with a dashed line in the theme's caution colour; point at it to see the add-in's name and message. The Editor pane (Review › Spelling & Grammar) lists these issues under Add-in suggestions, with Change and Ignore.

Not yet: no sandbox and no signature check on downloads. Ignore lasts until the document is closed. Comments are not checked.

## 3. Insert tab

| Feature | Where | How it works | Not yet |
|---|---|---|---|
| Screenshot | Insert › Illustrations › Screenshot | After 3 seconds the screen is captured. Bring the window you want to the front during the countdown. In Screen Clipping, drag (or type X, Y, Width, Height) and pick Insert, or Insert Whole Screen | No list of open windows; only the main screen |
| 3D Models | Insert › Illustrations › 3D Models | Pick an STL or OBJ file. It goes in as a shaded picture | It can't be turned with the mouse afterwards; one colour; no FBX or GLB |
| Online Video | Insert › Media › Online Video | Paste the video address or embed code, add a title, Insert. Ctrl+click (⌘+click on a Mac) plays it in the browser. Saved as .docx, Word sees an online video it can play | Doesn't play inside the document |
| Online Pictures | Insert › Illustrations › Online Pictures | Search, pick a result, Insert | Needs a pictures add-in |
| Ink Equation | Insert › Equation menu › Ink Equation (also Equation › Tools) | Write with mouse or pen (Write, Erase, Clear). Type or correct the equation in the box below, then Insert | Recognition needs a handwriting add-in; without one, type the equation |

## 4. Home and Layout tabs

| Feature | Where | How it works | Not yet |
|---|---|---|---|
| Dictate | Home › Voice › Dictate | The first time, press Dictate: the Dictate pane opens on the right, beside the page (not over it), so the words stay in sight as they are typed. Pick Download speech model (293 MB)… there; say yes once it names the size, source (Hugging Face, openai/whisper-base) and licence (Apache-2.0). It is kept in the settings folder under speech/base (293 MB of disk; about 0.5–0.9 GB of memory while dictating). Tiny (154 MB, less accurate) and Small (969 MB, better for Hindi and other languages, slower) are the other choices. Then press Dictate (or Start Listening), speak, and pause: each phrase is typed at the caret, one Undo per phrase, and the page keeps the keyboard so you can edit between phrases. The pane says Listening… in words and shows the last phrase; press Dictate again, Stop Listening, or close the pane to stop. Like any task pane it can be resized, floated or docked on the other side. Pick the language in the pane (the editing language, Detect, English, Hindi and more). Transcribe an Audio File… takes a WAV recording (16-bit PCM, mono or stereo, at most 32 MB). Recognition runs on this computer; nothing is sent anywhere. Scripts: `tools.speechModel`, `tools.dictate {"path"}`. On macOS, allow the microphone when asked (System Settings › Privacy & Security › Microphone) | Live listening is on macOS and Windows only for now (Linux and BSD builds transcribe recordings). Hindi with the base model often has wrong words; Small does better. No voice commands ("new line", "comma") and no punctuation by voice |
| Fonts from Word documents | Status bar: the fonts button, then its menu. Home › Font shows the font the document asks for | Calibri, Cambria, Arial, Times New Roman, Courier New and Georgia are drawn with open fonts that have the same widths (Carlito, Caladea, Liberation Sans, Serif and Mono, Gelasio), so lines and pages break as in the font, and nothing is flagged. Aptos (Liberation Sans), Segoe UI and Trebuchet MS (Selawik), Consolas (Liberation Mono), Calibri Light, Candara and Corbel (Carlito), Garamond (EB Garamond, desktop only), Tahoma and Verdana (Liberation Sans) are drawn with fonts that look alike, without the warning sign. The status bar's menu says which font draws each, and whether lines can break differently. Fonts with no chosen substitute keep the warning sign | Aptos has no open font with its widths: documents in it can wrap differently. Century Gothic has no open look-alike yet. Aptos is still offered as a link to Microsoft's free download (the app does not download it) |
| Asian Layout | Home › Paragraph › Asian Layout | Combine Characters, Two Lines in One, Fit Text (select text, Fit Text…, type the width in points; Remove takes it off), Character Scaling | Fit Text shows no current text width |
| Set Default Paste | Home › Clipboard › Paste menu › Set Default Paste | Choose what Ctrl+V keeps, from this document and from other programs | Picture placement, style conflicts |
| Selection Pane | Home › Editing › Select › Selection Pane, or Layout › Arrange › Selection Pane | Select, hide or show objects, listed topmost first. Double-click or F2 to rename; names are saved in .docx. Bring Forward and Send Backward change the stacking order, in the body and inside table cells, headers, footers and text boxes | The pane lists body objects only. An object in a table cell stacks with the other objects of its cell, not with the body's objects around the table |
| Grid and Guides | Layout › Arrange › Align › Grid Settings | Snap to guides, objects and the grid; grid spacing; grid origin (the margins, or a point you choose); show every Nth line | Paragraph guides |

## 5. Design tab

| Feature | Where | How it works | Not yet |
|---|---|---|---|
| Fill Effects | Design › Page Background › Page Color › Fill Effects | Gradient (5 directions), 14 patterns, 8 textures, or a picture, behind every page | Transparency, preview |

## 6. Mailings tab

| Feature | Where | How it works | Not yet |
|---|---|---|---|
| Envelope Options | Mailings › Create › Envelopes: the Delivery and Return address options sections | Font, size, and place from the left and top edge for each address | |
| Envelope printing options | Mailings › Create › Envelopes: Printing options section | Feed method, face up or down, clockwise. When you print (or Save these pages as PDF), the envelope page is turned and placed for the feed; the letter's pages are unchanged. File › Print's preview shows the envelope the same way. With several pages per sheet, printing the envelope is refused with a message: print it 1 page per sheet, or choose pages without it | Face up or down is left to the printer; left, center and right differ only when a paper size is chosen in the print settings |
| Custom labels | Mailings › Create › Labels: Label › Custom label… | Page size, label size, margins, pitches, number across and down. A sheet that doesn't fit is refused | Label vendors' lists |

## 7. Review tab

| Feature | Where | How it works | Not yet |
|---|---|---|---|
| Block Authors | Review › Protect › Block Authors (menu: Unblock All) | Locks the selected paragraphs for your user name. Other authors can't change them. A lock with your name shows in the margin. Saved in .docx. While co-authoring on a server (section 11), the server grants the lock and every author's copy refuses edits inside it | Without a server, only on this computer |
| Translate | Review › Language › Translate | Pick the target language, then Insert or Copy | Needs a translate add-in |
| Check with Add-ins | Review › Proofing › Check with Add-ins; also as you type | Lists what proofing add-ins found. As you type, their issues are underlined and listed in the Editor pane with Change and Ignore | Needs a proofing add-in; the Check with Add-ins dialog checks the body only |

Co-authoring on a server is in section 11. How to run the server is in docs/coauthoring-server.md.

## 8. View tab and Read Mode

| Feature | Where | How it works | Not yet |
|---|---|---|---|
| Read Mode Layout | View › Views › Read Mode, then View › Layout in Read Mode | Column Layout (text in columns) or Paper Layout (the printed pages, one or two at a time). Arrow keys and Page Up/Down turn pages; with two pages side by side a turn moves both. The status bar's zoom controls are hidden in Paper Layout | The page row's Next button stays on at the last spread when it holds the last page |
| Move between parts of the window | F6, Shift+F6 | F6 moves the keyboard from the page to the status bar, each open pane, the title bar and the ribbon, then back to the page. Shift+F6 goes the other way | |

## 9. For scripts and agents

Every feature above is also a command: wordcraft-cli run, the MCP server, and the control channel can use it. Some examples: insert.screenshot, insert.model3d, insert.video, insert.inkEquation, review.translate, review.blockAuthors, share.coauthorConnect, share.coauthorStatus, addins.install, design.pageFill, mailings.labels. To list all commands with their parameters, run wordcraft-cli commands.

## 10. Stacking order of objects

Layout › Arrange has these choices, in the Bring Forward and Send Backward buttons and their menus:

- Bring Forward and Send Backward move an object one step up or down among the objects on its page.
- Bring to Front and Send to Back move it to the top or the bottom of its whole layer (the body with its tables, or one header, footer or text box), as Word does, so it stays on top whichever page its text moves to.

This works the same in the body, in table cells, in headers and footers, and in text boxes.
- Bring in Front of Text and Send Behind Text move it between the layer in front of the text and the layer behind it.

The order is saved in .docx.

## 11. Co-authoring on a server

Several people can edit one document at the same time through a co-authoring server that you run. TuraWord comes with a small reference server, `wordcraft-coauthor-server`; docs/coauthoring-server.md says how to build it, run it and put it behind nginx with TLS.

| Feature | Where | How it works | Not yet |
|---|---|---|---|
| Co-author on a server | File › Share › Co-author on a Server… (the ribbon's Share button opens File › Share) | Type the server address (`wss://…`), your token and a document id, then Connect. The first person to open a document id shares their document; the others get that copy | Only the body's paragraphs and tables are shared: headers, footers, styles, comments and pictures added while connected are not |
| Who is in the document | The status bar shows "Co-authoring: 3 people"; click it for the names. The dialog lists them too | Updated as people come and go | Other people's carets are not drawn |
| Edits by others | Arrive as you work. Undo takes back only your own edits | Whole paragraphs are merged: when two people change the same paragraph at once, the later change wins and the other person sees a notice in the status bar | No merging inside one paragraph |
| Block Authors while connected | Review › Protect › Block Authors | The server grants the lock and tells everyone. A blocked paragraph can't be edited from any copy. A lock ends when you unblock it, or a while after you disconnect (the server's lease, two minutes by default) | |
| Stop | File › Share › Disconnect, or Disconnect in the dialog | Your copy stays open as a normal document | |

What to set up: the server address and a token from whoever runs the server. Plain `ws://` works only to a server on this computer, for testing. Co-authoring isn't available in the web version yet.
