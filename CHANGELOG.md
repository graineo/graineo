# graineo – History and Changes

**RAW & Film, with Foveon support.** graineo is a photo app for macOS, Windows and Linux: a library, raw processing for Foveon, Bayer, and X-Trans cameras, and physically based film simulation with a darkroom.

The road to 1.0, in stages. Image processing was checked against references all along the way: the manufacturer's software for Foveon, camera JPEGs, color charts, and film datasheets.

---

## 0.1 – 0.4 · Opening and Developing Foveon Files

Where it all started: open and develop Sigma raw files (X3F) from every Foveon generation.

### Foveon
- Merrill, Quattro, and the older Foveon cameras (SD9 through SD15, DP1/DP2)
- GPU noise reduction, with separate luminance and color controls
- Camera color modes, white balance, eyedropper, Fill Light
- Layer Mixer: map the sensor layers freely to red, green, and blue (e.g., for infrared)
- Black & white as a channel mixer
- Export to JPEG, TIFF, and DNG

### Film
- Physically based film simulation built on spektrafilm: 22 films, paper, grain, halation
- Intensity slider to blend between your edit and the full film look

### Interface
- IBM Plex Mono, near-black theme, fixed side panels
- Histogram, waveform, vectorscope; loupe up to 400%
- Crop with aspect-ratio overlays, perspective, auto straighten

---

## 0.5 – 0.13 · One Library, Every Camera

The Foveon converter grows into a photo app for your whole collection.

### Library
- Folders, collections, smart collections, keywords, stars, color labels, virtual copies
- Import a Lightroom catalog (read-only), develop settings included
- Full-text search with fields like `lens:` and `aperture:<=4`
- Search by meaning, entirely on-device; "Similar Photos"
- Move and rename with ⌘Z; picks up changes made in Finder
- Card import, duplicates, daily backups

### Other Cameras
- CR2, CR3, RAF, DNG, ARW, plus JPEG, HEIC, TIFF, PNG
- White balance, tone curve, HSL, color grading, sharpening, noise reduction, lens correction
- Sensor view for Bayer and X-Trans: clipping, headroom, noise, mosaic
- GPU processing from demosaicing to the finished image
- HDR with gain maps (e.g., iPhone), preserved on export
- Lens correction with lensfun data

### Editing
- Local adjustments: brush, gradients, color and luminance masks
- Local adjustments from Lightroom come over as masks
- Retouching: clone stamp and heal with automatic source detection

---

## 0.14 – 0.28 · The Darkroom

Film simulation gets a room of its own, plus its own films, built from the manufacturers' datasheets.

### Films and Papers
- Original black & white films: Tri-X, T-Max, HP5, FP4, Delta, Acros II, APX, Scala, Ortho Plus
- Grain based on the granularity values in the datasheets
- Four original color films: Kodachrome 25, Gold 800, Ektachrome E200, Superia 200
- Ilford Multigrade papers with grades 00–5, paper tone, pre-flash
- Push/pull, lens filters, a typical print for each film
- Info cards for every film and paper, with sources for every fact

### Darkroom
- Three pages: negative, paper, print
- Test strips, contact sheet, contact print with sprocket holes
- Zone display, recipe book, paper borders and paper texture
- Grain loupe, diffusion, export film rendering as a LUT

### Safety
- Moving, renaming, and importing are all-or-nothing, even if interrupted
- No more partially written files on export

### Interface
- Module bar: Library · Develop · Darkroom

---

## 0.29 – 0.45 · Tools, People, and English

Lots of new tools, face recognition, and a second language.

### People & Search
- Find and recognize faces, entirely on your Mac
- Suggestions, groups of unnamed faces, alerts for likely wrong names
- Names are written to XMP as face regions
- Search titles, captions, and location info stored in files

### Editing
- Tool rail on the right edge, each tool with its own panel
- Crop: level the horizon in two clicks, rotate, guides
- Retouching built in: heal, clone, red eye
- Black & white mixer, calibration, mixing triangle for Foveon
- Removes X-Trans false color along fine edges
- Assistant for profiling your own lenses
- Export in sRGB, Display P3, Adobe RGB, ProPhoto

### Library
- One import dialog: add in place, copy, or move
- "Not in Catalog," delete with confirmation, Trash for NAS drives
- More legible type and better contrast

### Languages
- English interface, switch without restarting

---

## 0.46 – 0.64 · Apple Photos, Video, Windows, Updates

The library becomes ready for everyday use.

### Library
- Previews reflect edits instantly
- Sliders in the grid apply to all selected photos
- Apple Photos integration (read-only), including albums and people
- Video playback
- Browse by date
- People view with yes/no from the keyboard
- Adjust capture time without touching the originals
- Films and presets preview on hover
- Film looks: ready-made styles combining film, paper, and print

### Speed & Stability
- Much faster import
- No more "database is locked" errors
- Detects corrupted file listings from NAS drives

### Platforms
- First Windows version
- Separate build for Intel Macs
- In-app updates, signature-checked before installing

### Export
- Size limits, reorganized export dialog

---

## 0.65 – 0.88 · Locations, Speed, Quiet

Photos live on your Mac, on external drives, and on the NAS. graineo became reliable there – and quiet.

### Locations
- "Move To…" for folders, every file verified as it's copied
- Find moved folders and relink them
- Offline copies for photos on disconnected drives
- Edits are stored in the library; XMP sidecars next to photos are optional
- Second backup destination, e.g., a NAS
- Recovers damaged X3F files where possible
- Quick Look for X3F in Finder

### Speed and Quiet
- Smooth browsing, even from a NAS
- Zooming and panning never trigger re-rendering
- The app no longer slows down over time
- Much lower CPU load; background work runs on efficiency cores
- ⌘Q quits immediately, saving changes first
- Disabled buttons tell you what's running

### Editing
- Dehaze
- Noise limiter for shadow lifting
- Compare looks side by side
- Reorganized Darkroom

---

## 0.89 – 0.100 · Foveon Color, Export, Five Languages

Round after round of work on Foveon color, each time measured against exports from the manufacturer's software.

### Foveon
- Unedited X3F files open with the in-camera settings
- Merrill: fixes for black & white shots and high ISO
- Quattro: neutral highlights, no blue cast with "Automatic (natural)"
- Quattro: binning at high ISO
- Older Foveon cameras: white balance read from the file

### Export
- Wide color spaces rendered directly
- Linear DNG, optionally with the X3F embedded
- 32-bit TIFF, OpenEXR, 16-bit PNG, sensor layers
- "Original" format: copied as is

### Library
- Manage the library: folders, collections, keywords, all with ⌘Z
- Soft proofing and gamut warning
- Clean up RAW+JPEG pairs and duplicates
- New import window; resume interrupted imports
- Cache size limit

### Search
- Stutter-free search, even in large libraries
- Search fields in every language
- Three levels of semantic search, the best one multilingual

### Lenses
- "Add Lens" assistant with a printable grid chart

### Stability
- Broken files show a message instead of crashing the app
- graineo never writes to other apps' libraries

### Languages
- Japanese, French, and Spanish

### Interface
- Tooltips with keyboard shortcuts

---

## 0.101 – 0.106 · Name, Brand, People

The app is now called graineo and gets its own mark.

### Name and Brand
- Icon: a camera aperture in the colors of the Foveon layers
- Wordmark set in Syne Medium

### Foveon
- Quattro color rebuilt
- Merrill: gentler hot-pixel repair that keeps fine lines intact
- New detail processing after noise reduction

### People
- People as a view of its own, with filters and ⌘Z
- No waiting, even with huge numbers of faces
- Face crops line up correctly on rotated photos

### Interface
- Status display shows only what matters to you
- All five languages complete

---

## 0.107 – 1.0 · Polish and Release

Everything merged, re-measured, and the whole app reviewed end to end. Merrill and older Foveon cameras look like they came out of SIGMA Photo Pro, and Quattro comes close – compared across more than a hundred photos.

### Foveon
- New processing for older Foveon cameras; skies without a pink cast
- **Sigma-Analog** (Merrill only): black & white film straight from the sensor layers
- Sigma-Analog: grain replaces sensor noise, depending on ISO

### Other Cameras
- Ricoh GR and Fujifilm X100 less oversaturated
- Photos start out neutral; the camera's picture style is one click away as a look
- Black & white looks with no leftover color

### Film
- Film simulation matched step by step against the original spektrafilm
- Tungsten films without a blue cast; halation correct for each film
- Black & white films now see colors correctly instead of like infrared
- "Like film" grain: coarser in the shadows, finer in the highlights
- Film shelf with a 100% crop for each film

### Editing
- Tone Equalizer: lift shadows while leaving highlights untouched
- People → Develop and back
- Re-import from Lightroom, keeping your own changes

### Safety
- Restore the library from a backup, or just browse it
- Backups compressed and verified before replacing anything
- No more half-installed updates; if the new version won't start, the old one comes back
- "Report a Problem…" without paths or names; nothing is ever sent automatically

### Full Review
- Data handling, image processing, and updates systematically checked for bugs
- Tested with broken files and absurd settings
- Everything found has been fixed

### Known Issues
- Quattro at high ISO still visibly differs from the manufacturer's software
- Fujifilm X100: shadows with automatic dynamic range
- Grain on slide film, until checked against real slide scans
- GPU diffusion is only an approximation

---

## 1.0.1 · Fixes

- **One graineo per library:** starting graineo a second time with the same library now stops right away with a clear message, instead of two windows overwriting each other's changes.
- **Backup view:** "Import…" is grayed out there, with the reason in its tooltip.
- **Noise reduction for Canon sRAW/mRAW** (and linear DNG): the sliders now work; before, they said the format was not supported.
- **Cropping:** larger grips at corners and edges, a margin around the photo so corners never sit at the window edge, and the grip you press is the one you get. ⇧ keeps the aspect ratio while dragging a corner; double-click inside the frame applies the crop.
- **Remove photos from a collection:** context menu "Remove from …", File → Remove from Collection, and ⌫/Delete inside a collection (the photo and its file stay; ⌘Z undoes it).
- **Quattro highlights:** bright colored lights (lamps, sunsets) keep their color instead of turning almost white; only fully blown areas become white.
- **Merrill highlights:** bright, strongly coloured petals and lights keep their colour instead of turning white.
- **Changed shortcuts:** ⌘⌫ now moves the selected photos to the Trash (with confirmation), also inside a collection. "Delete Rejected Photos…" moved from ⌘⌫ to ⌘⌥⌫.
- **"Not in library":** the number next to it now counts photos (the folder count is in the tooltip); choosing it from a single photo opens the list of folders instead of an empty view; each folder has its own "Import…" button; while searching, the current step is shown (location, folders checked, photos found).
- **"Not in library" layout:** calm, evenly spaced rows grouped by reason, with folder name, path, photo count, size, and "Import…" in aligned columns.
- **Settings from SIGMA Photo Pro:** clearer note when a photo starts with settings saved by SIGMA Photo Pro
- **Older Foveon cameras:** SD9, SD10, and SD14 files open about a second faster (reading the raw data is over 20× faster, with identical results).
- **First picture of Classic cameras is exact:** SD9 through SD15 and DP1/DP2 photos open directly with the final rendering, instead of a brighter preview that changed a moment later.
- **Foveon cache kept across updates:** computed Foveon results now stay valid after an update, unless the update changes how they are computed.
- After changing settings, outdated intermediate images are no longer shown.
- **Exported JPEG, TIFF and PNG files now carry camera, lens, aperture, shutter speed, ISO, focal length and capture date** (for Foveon files too). Serial numbers are never written.
- **Export: choose how much metadata goes into the file; by default only shooting data and copyright.** "All" adds stars, label, keywords and caption; the location (GPS) is a separate switch, off by default.
- **Import:** memory cards are detected while the dialog is open (and disappear when taken out); counts are consistent; RAW+JPEG pairs can be imported as RAW only; photos already in the library are recognised, also when only their RAW was imported before.
- **English names in the data:** Database, file and setting names are now English; existing libraries and settings are migrated automatically on first start, after an automatic backup. The first start after the update shows progress while the library is converted; this takes about half a minute.
- **Editing many selected photos at once no longer freezes the app:** with several photos selected, the sliders change only the active photo; a band below the histogram shows what is not applied yet and offers "Apply to n photos" (relative: the same change on every photo, or equal: the same value). Changes are applied in the background with progress and can be cancelled; ⌘Z takes them back in one step. Previews follow gradually, visible ones first.

## 1.1.0 · Library, Start and Import

- **Visible switches for panels and lights:** two subtle buttons at the right end of the top bar toggle the panels (Tab) and the lights-out mode (L); the tooltips show the shortcuts. When the top bar is hidden or the lights are dimmed, a pale button in the bottom right corner brings everything back with one click, so there is never a hidden way out.
- **Notice before the first model download:** face recognition no longer downloads its model (39 MB) on its own. A notice in the app window asks first ("Download" or "Later"); nothing is downloaded before you confirm, and "Later" asks again at the next start.
- **Clear Windows file errors:** Windows error codes are explained in plain words in every language (access denied by "Controlled folder access", file in use by OneDrive or the virus scanner, invalid or too long path, no space, cloud placeholder). Paths are shown without the `\\?\` prefix, and before an export, import, or move graineo checks that the destination folder is writable and says so up front.
- **Smooth hand-over to the exact image:** when the exact version of a photo replaces the fast preview, it now fades in over 200 ms instead of jumping (not while dragging sliders, zooming or switching photos; skipped with macOS "Reduce motion").
- **Lightroom import:** titles and GPS locations come along (shown in Info, titles are searchable and exported with "All"); your own changes stay on a new import. Catalogs of a newer format than tested are read anyway, with a note, and missing tables or columns no longer stop the import. The report lists what is not taken over (AI masks, range masks, subtracted mask parts, point color, remove-tool spots, keyword synonyms, stacks, labels without a color). "Edited" counts the same photos when checking and after the import. Labels from custom label sets keep their text (searchable) instead of being dropped.
- **Face detection on Windows and Linux:** graineo now finds faces on every system. Outside macOS it uses the small YuNet network (MIT, 232 KB), built into the app and computed by graineo itself, so nothing is downloaded and nothing leaves the computer; faces are then recognised as on the Mac. Because the computer does the work itself, automatic face detection is off by default there and can be switched on in Settings → Library → People. macOS keeps using Apple Vision. Face networks also compute about twice as fast on Windows and Linux (SIMD matrix products).
- **Darkroom film shelf shows the whole photo and fills in quickly:** each film row shows the whole photo with that film again (instead of a 100 % crop), using the same tiles as "Film & Look". The tiles are computed from one small image per photo, visible rows first, the rest quietly in the background; they no longer wait for the full resolution. Paging to the next photo reuses the calibrated films.
- **A new filter bar for the library:** search and the FILTER button share the first row; the button shows how many metadata columns filter and which. Marks, stars, labels, photos/videos and RAW+JPEG sit in the second row, sorting on the right. Below the photos: the count, a symbol to save the current filter as a smart collection (it finds exactly the photos the filter shows), the thumbnail size and rotate / jump-to-selection.
- **A friendlier start:** the empty library shows three clear ways in (import photos, take over a Lightroom catalog, just look at a folder) and, on the Mac, a quiet link to connect Apple Photos. The import dialog says what happens with your files in each mode, tells you why a button is disabled, and shows chosen folders in a clear field.
- **Look at a folder without importing it:** a bar says so, with "Add to library" and "Close"; ratings are only written next to the photos if you switch that on.
- **Catalog import, checked first:** "Check" shows how many photos, collections and keywords would come along before anything is written; the report lists what was not taken over (for example AI masks). graineo now refuses to merge a second, different catalog into a library that already holds another one, and a catalog with missing parts no longer clears values you already have.
- **Linux (experimental):** graineo builds on Linux for x86_64 and aarch64; the face finder, the film shelf and everything else run there too. No signed packages yet, no hardware testing.

## 1.2.0 · History, Keywords and Collections

Existing libraries open as before; a few small tables are added automatically, with no migration step. Image processing is unchanged.

- **Edit history:** every photo and virtual copy keeps a lasting, named history of its edits in the library. The list in "Presets & History" shows the newest step on top; click a step to jump to it, hover to preview it, and right-click to save it as a version, compare it with the current state, collapse the history up to there, or delete it. Pasting, syncing or resetting several photos adds one step per photo, and one undo takes the whole command back. The edit history of an imported catalog is shown read-only next to it. History can be switched off and cleared in Settings → Library.
- **Undo in time order:** ⌘Z always undoes the most recent action, whether it was an edit, a rating, a move or a library change, and ⇧⌘Z redoes it.
- **Arrange collections:** drag collections and collection sets into your own order, or use "Arrange", "Sort by Name" and ⌥⌘↑/⌥⌘↓; everything can be undone. Expanded sets stay open after a restart, and a new catalog import or the Apple Photos sync keeps your order.
- **Keyword hierarchy:** keywords form a tree in the filter column and in the new "Arrange keywords …" dialog (⇧⌘K): rename, nest, move, merge and delete with or without children, all undoable. Whole branches can be marked "do not export"; exports write keywords with their parents and never person names. Search for paths such as `keyword:="Places > Paris"`, and let graineo suggest clean-ups (spelling, singular/plural, multi-word names, keywords that almost always go together); nothing is applied without your choice.
- **Focus point:** ⇧F shows where the camera focused (Canon, Sony, Fujifilm, and Exif subject area), and a click zooms to 100 % right there.
- **Performance report:** Help → "Create Performance Report …" times graineo's real processing steps on a few of your photos and writes a report without paths or names. A small local timing log can be switched off in Settings.
- **Also:** faster filter columns in large libraries, a two-finger swipe on a fitted photo no longer changes the zoom, Apple Photos albums no longer accept dropped photos, and disabled menu items tell you why. Findings from two internal data-safety and logic reviews are fixed, among them keyword changes that could lose keywords after a late error and backups before large actions that replaced the daily backup.

## 1.3.0 · Series, Camera Looks and Printing

Existing libraries open as before; a few small tables are added automatically, with no migration step. Foveon processing is unchanged.

- **Series and stacks:** graineo quietly groups photos taken in quick succession of the same subject into series, and recognizes exposure brackets. Collapsed series show one tile with a count; expand with S, group your own selection into a stack with ⌘G, rate a whole series with ⌥ + rating key, everything undoable. A culling view (N) compares two to four photos with linked 100 % zoom, shows a light table and a duel mode, and gives sharpness, blur, clipped highlights and, on the Mac, closed-eye hints. graineo suggests a best photo with its reasons but never picks one on its own. Stacks from an imported catalog come along. Series detection can be switched off in Settings → Library.
- **Camera colors for Fujifilm and Ricoh:** the standard rendering of the FinePix X100, X100V, GR and GR III now uses hue tables matched against camera JPEGs of our own shots in the standard style, checked on separate shooting days.
- **Camera Looks:** a new window (Film & Look, or the Photo menu) lists your cameras and picture styles, says honestly whether a look can be learned from your photos, and learns one in the background from your raw files and their camera JPEGs. A learned look is only offered when it measurably comes closer to the camera JPEGs on photos from other days; you compare Neutral, Current, New and the camera JPEG side by side, keep earlier versions, and can share looks as `.x3look` or `.cube` without photos or shooting data.
- **Match camera JPEG:** a per-photo tone curve for any raw camera, taken from the camera JPEG or the embedded preview; colors stay, never on by default.
- **Selection tools, all on your computer:** bitmap masks with a red overlay (⇧O); "Subject" and "People" from the system's image analysis on macOS; "Click selection" on every system (an optional 45 MB module); place names from GPS positions, offline, searchable and as a filter column; keyword suggestions from the image content (with the SigLIP 2 search model) that you accept or dismiss, never applied automatically; "Remove objects" in the retouch panel (an optional 208 MB module) fills a clicked spot with content invented from its surroundings, computed once and stored with the photo.
- **Printing:** a print room (⌘P) with page layouts, grids, contact sheets and templates, output to a printer (macOS), PDF, JPEG or TIFF at 240–720 ppi, Adobe RGB or sRGB pages, and output sharpening for glossy or matte paper. Photos are printed from the full-resolution developed version, through the same path as the export.
- **JPEG XL export:** lossy or lossless (8 or 16 bit), in all color spaces of the export, with metadata. Pure Rust encoder, on every platform.
- **Browser access (off by default):** while graineo runs, a tablet or another computer on your home network can browse the library, rate photos and make basic adjustments in a web browser. HTTPS with a private certificate authority, pairing by one-time code or QR code, per-device expiry and view-only mode, home network only, automatic switch-off. See the privacy note.
- **Operating modes for slower computers:** Settings → Develop → Performance offers Automatic (default), Exact and Economical. They only change when graineo computes, never the result. Processing threads follow the physical cores, and work ahead of time waits for enough free memory.
- **Masks, rebuilt:** all masks of a photo in one list with name, on/off switch, strength and order; each mask is made of parts you add (+), subtract (−) or intersect (∩). "+ New mask" offers Subject, Background, People, Click selection, Depth, Sky, parts of a face (macOS), drawn shapes, and colour and luminance ranges (with a pipette). "Depth" lets you pick Near, Middle or Far segments of the photo and click single segments in or out; "Sky" only offers a mask when the photo really shows sky. Edge sliders grow or shrink a selection, and "Refine edge" snaps drawn masks and ranges to the edges of the photo.
- **Display at the top of the Edit panel:** histogram, RGB parade, waveform or vectorscope (with skin-tone line and zoom), in three sizes, with a pin that keeps it in view while the panel scrolls.
- **Apple's RAW engine, compared (macOS):** the Sensor panel shows graineo and Apple's own RAW processing side by side and lets you switch a photo to Apple's engine, with the decoder version of your choice (including RAW 9 on macOS 27 for the cameras that have it). graineo stays the default. Nikon "High Efficiency" files (HE and HE★ from the Z 8, Z 9, Z f and others) are developed through Apple's engine on a Mac where macOS supports them (reportedly from macOS 26.4); everywhere else graineo shows the camera's preview and says that it cannot develop them yet.
- **Nikon:** NEF thumbnails are about ten times faster, the lens of Nikon SLRs is read from the file, Coolpix NRW files open and can be edited, and NEF and NRW appear in the list of default-app formats.
- **FinePix X100:** photos taken with a dynamic-range mode (DR200, DR400) are brightened by 1 or 2 stops as the camera does, so they no longer render too dark. Existing edits of such photos change accordingly, except photos that carry imported starting values.
- **Viewing a folder (⌘O):** a band in every view (library, Develop, darkroom) now names the folder, explains in a "?" card what is saved where (develop edits as XMP next to the photo, ratings only with the switch) and offers "Add to Library…" and "Close". The left panel says that the library is not the viewed folder.
- **Before updating:** masks made with the new features cannot be read by 1.2.0. If you go back to 1.2.0 afterwards, saving can discard the edits of Sigma photos and virtual copies; restore them from the daily backup. 1.3.0 and later versions protect the edits of newer versions and never overwrite them.
- **Also:** grid thumbnails load from the leading edge while scrolling, the light dimmer switch stays in its place at the top right, a missing search index is built first after a restore, and findings from two internal data-safety and logic reviews are fixed.

---

## 1.3.1 · Your Own Looks

A small update.

- **Your own camera looks:** a look file in your data folder (`looks/<camera>/<style>.x3look`) now works like a bundled look: it is offered as "As shot" for photos with that picture style, selectable in the profile panel, and shown as "OWN LOOK" in the Camera Looks window. An own look takes precedence over a bundled one of the same name; damaged files are skipped, and nothing is ever overwritten.
- **Missing look:** a camera look that is stored with a photo but no longer available now says "Camera look not found – developed neutral".
- **Nikon HE files** developed through Apple's RAW engine: the sensor panel now says the sensor view isn't available for HE files, instead of "sensor data not readable".

## 1.3.2 · Fixes, the Eyedropper and Safer Deleting

A small update after the first reports from users.

- **Network drive connected again:** if a location (e.g. a NAS) was not reachable during a sync, its photos kept showing "Original not reachable" after the drive was mounted again (Develop locked) until graineo was restarted. The views now refresh as soon as the sync finds the files again. A drive mounted while another task runs, and several library folders on the same drive, are now all picked up.
- **Slimmer delete dialog:** the dialog only shows what exists: rows with a count of 0 (e.g. "0 entries whose file is missing") are gone, and the box with the "Also delete camera JPEGs" and "Remove entries for missing files" switches only appears when at least one switch can be chosen; switches that cannot be chosen are no longer shown greyed out.
- **Deleting described honestly:** a deleted photo is gone: the dialog now says the file (with its XMP next to it) goes to the Trash and edits, ratings, keywords and collections are permanently deleted (it used to say nothing is permanently deleted). Virtual copies get the same confirmation with their own text. Fixed: deleting a JPEG next to a raw also moved the raw's XMP (`NAME.xmp`) to the Trash; each photo now takes only its own XMP.
- **Face model download:** when the one-time download of the face model fails, graineo now says why (no connection/proxy, timeout, certificate, server error, cannot save, checksum), shows it in the "Prepare face recognition" window and lets you retry. The technical details (curl exit code, message, target path, free space) go to the error report. A second source is used as fallback when the first cannot be reached. Fixed a wrong source link for the face detector model. The "Load" button did not start the download before; it does now. The cause stays in the status line, and after a failure the window comes back with the cause and "Load" to retry. A write failure is reported as "could not be saved" instead of "no connection".
- **White balance tint now works as labeled:** for raw files of other cameras (not Sigma), the tint had the opposite sign, so "+" made the image greener instead of magenta. graineo now uses the same scale and sign as the DNG reference implementation and Apple's RAW engine ("+" = magenta; D55 = 5502 K/+10, D65 = 6504 K/+9.8). Tint values taken over from a catalog and the presets (Daylight, Cloudy, Fluorescent …) are now correct instead of too green, and the as-shot tint is shown with the right sign. Very blue white points now read as 50,000 K instead of 2,000 K. Existing edits are not converted: a custom tint you set in graineo now acts mirrored, so check photos with a custom white balance.
- **Sliders change values only when you use them:** a slider whose value lay outside its range clamped it just by being drawn and reported that as a change. With white balance, a photo whose as-shot or auto value was above 12,000 K (e.g. 50,000 K on a Leica Q3) was saved as a custom 12,000 K white balance without a single click and looked bluish; "Auto" turned into "Custom" the same way. Now every slider reports a change only on dragging, clicking, arrow keys, typing or a double-click reset; values outside the range are kept (knob at the end, number as measured). The temperature slider now spans the full 2,000–50,000 K range, and moving one of the two white balance sliders keeps the exact value of the other one. Number fields (export size, time shift, print sizes) and the JPEG quality no longer clamp existing values silently either.
- **Catalog white balance relative to the shot:** temperature and tint taken over from a catalog are now carried over as a distance from the catalog's own as-shot value (temperature in mired, tint as a difference) and applied to graineo's as-shot value, instead of as absolute numbers. The catalog's numbers are computed with its own camera profile; where its color matrices differ from the ones in the file (seen with Leica Q, Q2, Q3 and Sigma fp), the same numbers gave a clearly different color. Cameras whose matrices agree are unchanged. The reference comes from the catalog's develop history when the edits are taken over; photos taken over earlier get it the next time you take over the edits. Without a reference (XMP sidecars, photos never opened in the catalog's develop module) nothing changes.
- **White balance eyedropper, redone:** while you hover, a small loupe next to the pointer shows the preview pixels as sharp blocks (no smoothing, whole-number magnification: small squares are magnified a lot, 33×33 less), the sampled square as a thin frame exactly on the pixel edges with the clicked pixel marked by a dot, and what a click will set (Kelvin/tint; relative values for JPEG/HEIC/TIFF; channel gains for Sigma), or why the spot is no good: "Blown out" and "Too dark" (a click changes nothing, the eyedropper stays on), "Probably not neutral" (the light would lie far off the daylight/tungsten curve or above 20,000 K, e.g. foliage, sky) and "Outside the scale" (beyond 2,000–50,000 K, the spot would not come out fully neutral). The sample is taken from the linear camera data of the preview, over a square of 3×3 to 33×33 preview pixels (now 9×9 by default, − / + to change, remembered); pixels with a blown channel (judged per channel at its real clipping point; bright but unclipped whites are no longer rejected) and very dark pixels are left out, and outliers (hot pixels, edges, noise spikes) are trimmed around the median. ⇧-click adds another sample (mean of all, the eyedropper stays on); a click sets the white balance and ends; Esc or W ends. Every click is one history step (⌘Z / ⇧⌘Z). Samples belong to their photo and are dropped when you switch photos. With Apple's RAW engine the sample is converted back from the white balance the preview was rendered with.
- **JPEG/HEIC/TIFF: white balance 0/0 now means unchanged:** the relative tint counted from 0, but the white point of a finished image (D65) sits at +9.8 on the scale, so moving only the temperature slider added a green cast of about 10 tint units. Now 0/0 is the image's own white point. Note: a saved custom JPEG white balance with a tint other than 0 is now calculated mirrored like RAW, and so are saved presets, paste sources and XMP `DevelopSettings` with `raw.tint`; the displayed relative tint shifts as well, so such images can look slightly different.

---

## 1.4.0 · AI Denoising

- **AI Denoise shows its progress:** while the network computes, the status in the title bar says how far it is and how long it still takes ("AI Denoise 45 % · about 9 s left"), also with the panel closed, and briefly "done" at the end. Switching photos stops it right away. AI Denoise is now also available for Quattro and the older Foveon cameras.
- **AI Denoise for Sigma Merrill photos (optional, off by default):** the same switch and Strength slider now also appear under Noise & Foveon Detail for Merrill files. The network runs after Sigma's own noise reduction, which still removes the coarse color blotches, and roughly halves the remaining fine noise at ISO 1600–3200 while text and edges stay crisp. Bright point lights, stars and blown highlights keep the result without it, so no dark rings appear around them. With the switch off, the Sigma development is unchanged. Quattro and the older Foveon cameras are not included.
- **AI Denoise for raw files (optional, off by default):** a new switch in Details → Noise Reduction removes noise with a small neural network (RawNIND), with a Strength slider to mix it with the original. It works on the linear data after demosaicing, is computed once per photo at full resolution (about 18 s for 24 MP on an M1 Pro; the preview shows the photo without it until then) and the noise sliders below act on what is left. In tests with strong noise it keeps leaves, bark and fabric where the regular noise reduction smooths them. The model is a separate download in Settings → Modules (58 MB, GPL-3.0). Not for Sigma Foveon files.

- **Quattro: noise sliders greyed out:** for Sigma Quattro photos the Luminance and Color noise sliders did nothing visible: the noise reduction already runs while the photo is prepared, and any slider position other than the middle only switched that step off. The sliders are now greyed out with a tooltip. Stored values are untouched and the image looks exactly as before; Binning is unchanged. Merrill and the older Foveon cameras are unaffected.
- **Deleting many JPEGs is fast on network drives:** finding the sidecar files of each JPEG used to list the whole folder once per photo. Each folder is now listed once; results are unchanged.
- **Undo (⌘Z) closes its gaps:** ⌘Z now only takes back moves and renames made in the current session; before, ⌘Z in the grid with nothing newer to undo moved files back from earlier sessions, one older move per press. Collection and keyword changes and moves are taken back in the order they were made. Assigning or removing keywords, removing photos from a collection, the quick collection and naming faces can now be undone in every view, not only in the grid. A double-click reset of a slider is its own history step, so the dragged value can be brought back. Adding to or removing from the quick collection (B) and clearing it can be undone. Assigning a lens profile to a selection is one undoable step for all photos. Deleting your own preset can be undone.
- **Series numbers without gaps:** an expanded series could number its photos "1/4, 2/4, 4/4". A camera JPEG shown as part of its raw took a number of its own, and so did photos hidden by a filter. The numbers now count the photos you see, in the order of the tiles, without gaps; when some are hidden, the tooltip says how many of the series are shown. A collapsed series, its description, the "whole series" question and the series review no longer count a camera JPEG as a photo of its own.
- **Members of the open stack stand out:** when the active photo belongs to an expanded series or stack, the bracket line below that group is brighter with taller end marks, and the numbers of its photos are bright, while the numbers of other series and stacks are dimmed. The layout and the selection look stay as they are.
- **Grid no longer drifts after switching lists:** with a collection open, viewing a photo, choosing "All Photos" and going back to the grid, the grid first jumped to the photo and then slid for two to three seconds to an unrelated place further up. It now shows the photo at its place in the new list right away and stays there. The same applies whenever graineo places the grid itself (back from a single photo, jump to the selection, a new list starting at the top).
- **People view and keyword list no longer drift either:** the People grid (new list, back from a large photo, jump to a tile) and the keyword arrange list now land once at their target instead of sliding on.

---

## 1.4.1 · Brush Masks, Sharper 100 % View

- **Brush masks, reworked:** brush strokes no longer draw their centre lines; while you paint, the overlay shows by itself (switch it off with the button or ⇧O) and a ring at the pointer shows the size and where the soft edge starts. New **Density** slider caps the effect however often you paint over it. **Auto Mask** limits a stroke to colours similar to the one where it began (with a Tolerance slider). ⇧-click draws a straight line, ⌥ erases, `[` `]` change the size, ⇧`[` ⇧`]` the hardness.
- **Long brush strokes are fast:** painted strokes are now computed as one weight map instead of summing every dab. A wild 20,000-point stroke on a 24 MP photo takes about 0.6 s instead of 6 to 40 s, with identical results, and the "more than 100000 dabs" limit is gone. Using Density or Auto Mask saves masks in a newer format that older versions cannot read.
- **No jagged diagonals at 100 % (portrait and cropped photos):** once the full-resolution view arrived, portrait or cropped photos could show stair-stepped diagonals on screen (reported on Windows; exports were never affected). The view now uses the right scale and smoother filtering below 100 % and up to 200 %.
- **Camera colour modes for Sigma photos set to black & white:** Film & Look now also offers Standard, Vivid and the other camera modes (with colour thumbnails); one click switches back to colour and sets the mode.
- **Mask overlay steps aside while you hold a slider** and returns when you let go, so you can judge the effect.
- **No colour flash for photos switched to black & white:** a photo that had been set to black & white together with others briefly showed its old colour version in Develop before the black & white one appeared. Only matching views stand in now.
- **Smaller:** the selection frame of look tiles is no longer cut off on the left.

## 1.4.2 · Viewing Folders, More Formats, File Names on Export

- **Viewing a folder is clearer and does more:** a "Viewed" section in the left panel with a folder tree (no depth limit), a switch for including subfolders, Refresh (⌥⌘R, and quietly when you return to the window) and a note when the 5,000-photo limit is reached. The library below stands back, and one line says what works while you only view a folder. Functions that need the library (keywords, collections, rename, move, quick collection …) are greyed out with the reason instead of failing.
- **Windows Explorer menu:** Settings → General → "Offer in Explorer menu" adds "View with graineo" to the context menu of folders and photos (no admin rights needed).
- **Grid info lines:** Settings → Interface → Display: up to two lines under each tile (file name, capture date, camera, lens, exposure, size, file size, format). Off by default.
- **More formats work:** Olympus/OM System ORF (tiles were blank), Samsung SRW, Pentax PEF, Leica RWL, Panasonic RAW, Minolta MRW, Epson ERF, Hasselblad 3FR/FFF, Phase One IIQ, Kodak DCR/KDC and more are listed and developed; Canon CRW and Sony SRF/SR2 develop; previews are computed from the sensor data when a file has none. Lossy DNG files no longer come out pink, monochrome DNG no longer has a blue cast, and Galaxy S23 Ultra DNG falls back to Apple RAW on a Mac. Tested with 93 free raw files from many cameras.
- **Capture dates and camera data on Windows and Linux:** a built-in reader fills date, camera, lens, exposure and place from the file, so sorting by date works there.
- **File names on export:** build the name from pieces (original name, text, number, capture date, camera, title) with a live preview, save templates, choose what happens to existing files (add a number, replace, skip) and sort into sub-folders by date or folder. The export dialog is tidier, with the main button always in view.
- **Update check on Linux:** tells you when a new version exists and opens the release page.

---

## 1.5.0 · HDR, Photo Compare, Export for All Raws, Sigma Optimizations

- **Merge to HDR.** Combine an exposure series from the raw data into one new photo you can still develop in full (Bayer and X-Trans cameras). Choose the photos, then Photo > Merge to HDR (⇧⌘H); merging starts right away. In the new Merge tool you then pick the reference, switch single exposures on or off, set alignment and motion handling (Off, Standard, Fine), and paint which source counts where. Ghosts from moving subjects are handled automatically. The result is a virtual photo: it lives in the library next to its sources, takes no extra file on disk, and is recomputed from the originals when needed. An automatic tone suggestion and a Strength slider give you a starting point. Merging runs in the background with progress and can be cancelled or undone. "Merge All Series" finds series in a folder and merges them one after another. Your originals are never touched.
- **Compare photos.** Review a series side by side with linked zoom and pan; only the series is shown in the filmstrip while you compare. A tournament mode walks you through pairs until one photo is left; when you apply the result, the winner becomes the pick and the others are marked as rejected.
- **Navigator.** When you zoom in, a small overview shows where you are in the photo.
- **Export for all raws.** Linear DNG, OpenEXR and 32-bit TIFF are now available for every raw you can develop, not only for Sigma. Highlights above white are kept. For Sigma photos, a new option exports linear data with the camera matrix only.
- **Resize filter on export.** Choose how photos are reduced: Sharp (the default, unchanged), Balanced, Soft or Smooth. Your choice is remembered and saved with export presets.
- **Sigma SFD files (X3I).** X3I files from the sd Quattro H show up in the library and open for development. graineo combines the seven exposures itself, with progress and a cancel button.
- **Sigma Quattro, optimized.** Photos from ISO 400 upwards are processed with an optimized pipeline: cleaner color, fewer stray pixels, better highlights. The Luminance and Color noise sliders are active again, and a new Detail slider (seven steps from soft to strong) joins them. Parts of the processing run on the GPU. Binning is now off by default; photos you already edited keep their setting. While a photo is being computed, graineo keeps showing a clean picture instead of a rough intermediate one.
- **Highlight reconstruction for Foveon photos (new).** For Merrill and Quattro photos, areas where one sensor layer is blown are rebuilt from the layers that still hold information, so bright colored areas keep their color and detail instead of turning white. Highlight reconstruction is on by default for Merrill photos, off for Quattro (Settings → Develop → "Merrill: reconstruct highlights" and "Quattro: reconstruct highlights"; it takes a few seconds longer on strongly overexposed Quattro photos). Exports of Merrill photos with blown highlights therefore look different from earlier versions. For Quattro, two sliders, Highlight Color and Highlight Structure, set how much color and detail come back.
- **Printing uses the full Sigma processing,** so prints match the export.
- **Older Foveon cameras (SD9 to DP2x).** The noise sliders now take effect from ISO 400.
- **Bayer and X-Trans raws.** Deepest shadows no longer pick up a color cast, and bright saturated colors keep their detail near the highlights.
- **Reread metadata.** Photo > Reread Metadata (also in the grid's context menu) reads the shooting data of the selection, or of the folder or collection shown, again from the files: date, camera, lens, exposure, location, dimensions and orientation. If XMP sidecars lie next to the photos, you can choose to take over rating, keywords and label as well (off by default). Develop settings, virtual copies and collections are never touched, the files stay unchanged, and ⌘Z restores the previous values. The library now also notices when a photo file was replaced and reads its shooting data again, and once fills in photos with an empty date or camera. Portrait Sigma photos keep their shape in the filmstrip while their thumbnails load.
- **Printing.** The sheet is suggested in landscape or portrait to match your photos, and rows and columns swap when you switch.
- **Faster thumbnails** for Samsung SRW and Phase One IIQ files.
- **Smaller things.** A clearer scroll indicator on the filmstrip. The mask overlay stays hidden for as long as you hold a slider. Buttons follow one consistent hierarchy.

## 1.5.1 · Menu on Linux, Larger Interface, Foveon Detail Controls

- **Menu on Linux.** The full menu (File, Edit, Library, Photo, View, Window, Help) now appears in the window on Linux, with the same entries and shortcuts as on Windows.
- **Larger interface.** Interface size from 90 % to 200 % (Settings → Interface), and Shift+Ctrl/⌘ + Plus, Minus, and 0 to enlarge, reduce, or reset it. Ctrl/⌘ + Plus, Minus, and 0 zoom the photo in Develop and in the comparison; in the darkroom they keep switching the grain loupe.
- **Full-screen button.** A button at the right end of the top bar puts the window in full screen and back, like the F key.
- **Merrill: Fine detail and Structure instead of the Foveon detail switch.** The detail that the Foveon processing restores after noise reduction is split into two bands: fine detail (pores, skin texture, residual noise) and structure (eyelashes, hair, eyes, edges), each 0–200 %. Noise reduction now runs independently of how much detail comes back; 100/100 is the previous result, unchanged. New preset “Portrait (natural)” for calm, natural skin with clear eyes. Photos saved with the switch off keep their look.
- **More readable interface.** Settings → Interface: font IBM Plex Mono or IBM Plex Sans, and contrast Standard or High (brighter texts, clearer borders).
- Fixed lenses show “(fixed)” instead of “(fest)”, and capture dates follow the interface language.
- **Fine detail and Structure for Quattro and Classic.** The two detail sliders now also work for all Quattro models and the older Foveon cameras (SD9 to DP2x). Edges, hair and eyelashes stay crisp while skin and fine texture follow the sliders; 100/100 is unchanged. The preset “Portrait (natural)” works for every Foveon camera.
- **Fine detail and Structure on the GPU.** Changed detail values no longer move the noise reduction to the processor; the base is computed on the graphics card as fast as at 100/100.
- **Linear (scene).** A new entry in the camera profiles of Film & Look shows what the sensor measured: no tone curve, no camera look, no sharpening or noise reduction, white balance kept to the light of the scene. It looks flat on purpose – a starting point for your own editing; every slider stays available. Works for Bayer, X-Trans and Sigma photos.
- **HDR from Foveon single shots.** Exposure series of single X3F files (Merrill, Quattro and the older Foveon cameras) now merge like Bayer and X-Trans series: in Merge to HDR, in the Merge tool and in Merge All Series, with alignment, motion handling and a virtual result you can develop and export as floating point. Blown areas stay neutral white.
- **Darkroom:** "Bottom border" is now called "Extra at bottom" and explains that it is added to the paper border.
- Linux: the film list stays filled even when the program was copied on its own (the film data are now built in), and the package has `./install.sh` for the application menu (`--uninstall` keeps your library). If film data are ever missing, the darkroom and Film & Look say so instead of showing an empty list.
- Full screen and maximized windows: the top bar is no longer hidden under the title bar.
- “Highlight Structure” is now called “Highlight Detail”.
- Exports into a subfolder of a library folder are no longer added to the library as new photos.
- The filmstrip of a viewed folder shows thumbnails instead of placeholders.
- Detail controls inspired by Foveonic by H Dot.
- **New Auto (⌘U).** Auto now sets all tone and colour sliders together for a livelier result: a little more light in dark photos, deeper blacks, more separation and richer colour, while the mood of the photo stays. It works the same for Sigma and all other cameras.
- **Robustness.** All readers of files and texts from elsewhere (X3F, makernotes, imported catalogs and presets, XMP sidecars, EXIF, the face model) are now fuzz-tested. Damaged Sigma files no longer crash the app or reserve huge amounts of memory.
- **Foveon highlights.** White surfaces no longer keep yellow edges where they are blown; small specular highlights stay free of coloured dots (also on short exposures of the sd Quattro H). The sliders “Highlight Color” and “Highlight Detail” now also work for Merrill photos and at high ISO on Quattro, and the reconstruction of strongly overexposed Quattro photos is several times faster.
- **Camera profiles with their look tables.** Installed camera profiles (DCP) are read with their hue/saturation map and look table, so the profiles of one camera now look different from each other.
- **Whites down recovers highlights.** Lowering Whites now also brings bright areas just over white back into range, keeping their colour.
- **Output sharpening on export.** New export section “Output sharpening” for screen, matte or glossy print, three strengths, off by default.
- The Edit panel keeps its scroll position when a switch reopens the photo (for example Binning in Details) or while another photo loads; it no longer jumps back to the top.
- **Stronger Blacks slider.** Blacks now really sets the black point: −100 takes the darkest tones to black, +100 opens deep shadows clearly, mid-tones stay almost unchanged. Values imported from other raw converters act about as strongly as there. Auto uses Blacks for the black point of non-Sigma photos instead of a tone curve. Note: existing edits with Blacks changed will look different.
- Blacks in masks (local corrections) now works like the global Blacks slider. Note: existing masks with Blacks changed act noticeably stronger.
- Quitting while an HDR merge runs now asks whether to wait for it or cancel it and quit.
- “Reread metadata” has a help card, and undo also removes keywords the run created.

## Thanks

- **spektrafilm** by Andrea Volpato (GPL-3.0), film profiles CC BY-SA 4.0
- **spektrafilm-rs** by turbasvin (GPL-3.0)
- **x3fuse-core** by sagwaco (Apache-2.0)
- **Foveonic** by H Dot: idea of separate fine and coarse detail controls
- **dcraw** by Dave Coffin
- **darktable**, tone equalizer by Aurélien Pierre
- **rawler** (LGPL-2.1), **lensfun** (data CC BY-SA 3.0), **RCD**, **Markesteijn**
- **egui**, **wgpu**
- **SFace** (OpenCV Zoo), **CLIP**, **M-CLIP**, **SigLIP 2**
- **RawNIND** by Benoit Brummer (UCLouvain): UtNet2 denoising network, code and weights GPL-3.0, dataset CC BY 4.0 / CC0; ONNX package by the **darktable** project (darktable-ai)
- **MobileSAM** (Apache-2.0, weights MIT), **LaMa** (Apache-2.0, ONNX export by Carve), **tract**, **jixel** (BSD-3-Clause or Apache-2.0)
- Place names from **GeoNames** (CC BY 4.0)
- **IBM Plex Mono**, **IBM Plex Sans JP**, **Syne** (SIL OFL), **Phosphor Icons** (MIT)
- Datasheets from Kodak, Fujifilm, Ilford, and Agfa
- Free sample files: raw.pixls.us, Signature Edits, Wikimedia Commons

## Trademarks

SIGMA Photo Pro, Sigma, and Foveon are trademarks of Sigma Corporation. Film names, camera names, Lightroom, Camera Raw, Apple Photos, and macOS are trademarks of their respective owners. graineo is not affiliated with any of these companies.

## 1.5.2 · Polish

- Tooltips of profile tiles in Film & Look sit below the whole tile and no longer cover its name.
- Help cards have an even margin on both sides, so no line runs up to the right edge.
- The Noise limiter row in Develop always keeps its place (dimmed while the photo is not brightened), so Auto and undo no longer change the length of the panel.
- New Skin Tones section below the color mixer: Skin hue (rosier ↔ more golden) and Skin saturation act only on a fixed range of skin tones, the same for every skin tone; colors away from skin stay exactly as they are. The effect is smoothed along the skin and stops at edges, so skin in JPEGs stays even instead of blotchy.
- Camera defaults: in Edit, “Reset ▾” → “Set as default for <camera> …” stores chosen groups of the current settings as start values for that camera; they apply when an unedited photo from it is opened for the first time. Overview, change and remove under Preferences → Camera defaults; a small mark in the Edit panel shows when a camera has its own defaults. Reset stays neutral, with a separate “Reset to camera default”.
- Preferences → Develop: “Lens correction on by default” and a default for “Neutral highlights” for new photos.
- Preferences show their sections as a list on the left.
- Tone Equalizer redesigned: below the Balance slider a graph of the nine zones from −8 EV to 0 EV shows what acts (Balance plus zones, Balance alone dashed) over the histogram of the photo in the same brightness the equalizer works with. Click a point and drag it, step it with ↑/↓ (⇧ coarse), switch zones with ←/→, use the mouse wheel, double-click for 0, or double-click the value to type it. The nine zone sliders are gone; existing edits look exactly the same.
- New appearance setting (Settings → Interface → Appearance): Same as system, Dark, Medium, Light. Same as system follows macOS/Windows live. Medium is a dark grey, Light has light panels, menus and dialogs; the area around the photo follows with a neutral grey. Text and controls meet WCAG contrast in every theme, also together with high contrast.

## 1.5.2 · Appearance, Skin Tones, Tone Equalizer, Camera Defaults

- **Appearance.** Settings → Interface → Appearance: Dark, Medium, Light, or Match System (follows the system setting live). Surfaces and text are built in even steps with fixed contrast targets; the area around the photo stays neutral grey. Histogram, parade, vectorscope and the shooting info follow the theme.
- **Skin tones.** New section below the colour mixer with two sliders: Skin Hue (rosier ↔ more golden) and Skin Saturation. They act only on a fixed range of skin colours, the same for very light to very dark skin; everything outside it stays exactly as it was.
- **Tone Equalizer with a graph.** The section shows a curve over the zones with the photo's histogram behind it; drag the points directly. The detailed zone sliders are gone; values use the decimal separator of your language.
- **Camera defaults.** Save the current settings as the default for a camera (Edit → menu next to Reset all) and manage them in Settings → Camera Defaults, with the actual values shown. New global start values: lens correction on by default, and a start value for Highlight Neutral.
- **Settings** now list their sections vertically with icons.
- **Unknown cameras.** A raw file from a camera that is not supported yet now says so, names the model and suggests converting the file to DNG, instead of “cannot open”. On the Mac, graineo first tries the macOS raw engine. Damaged files are reported as damaged.
- Small fixes: tooltips of tiles no longer cover their names, help cards have even margins, the noise brake row keeps a fixed place, the history shows temperature in Kelvin.

## 1.5.3 · Fixes

- **Sigma Quattro: Shade and Fluorescent white balance.** X3F files from the dp Quattro, sd Quattro and sd Quattro H shot with the Shade or Fluorescent preset can be opened and developed again (thanks for the report on the DPReview forum). A preset the file has no data for now falls back to Auto instead of failing. The “Auto (Natural)” preset of the sd Quattro H is now recognised correctly.

## 1.5.4 · Tone Equalizer Handling

- **Tone Equalizer: scrolling no longer changes points.** The mouse wheel over the graph now only scrolls the panel. Click or drag a point to select it; arrow keys adjust it (⇧ coarse, ⌥ fine), ←/→ move to the next zone, Esc or a click elsewhere ends the selection, double-click resets a point.
- The value line of the Tone Equalizer fits in every language (two fixed lines).

## 1.5.5 · Lens Corrections for Many More Lenses, Search in Settings, Windows Fixes

- graineo no longer crashes when its window returns after the graphics card was switched or put to sleep; after any crash the app now really quits so it can be started again.
- **Long lists get a search field.** Collection, preset and collection-set lists stay within the window and scroll; from 15 entries a search field at the top filters as you type, Enter takes the first match, Esc closes.
- **Pentax PEF previews use the embedded full-size JPEG** instead of developing the raw data.

- **Settings can be searched.** A search field above the list of sections (⌘F while the settings are open) shows every matching setting from all sections at once, ready to use, grouped by section. The list shows how many matches each section has. Labels, hints and related words are searched (for example “dark”, “cache”, “fan”), in the current language and in English, regardless of case and accents. Esc clears the field and returns to the last section.
- **The library keeps sort order and thumbnail size across restarts.** Sort order (capture time, file name, stars), its direction, the thumbnail size, and whether the metadata columns are open were reset on every start (all platforms). They are now remembered.
- Subheadings inside panel sections (Tone, Presence, Sharpening, Defringe, film and darkroom groups, settings groups) now stand apart from the control names: small spaced capitals in a muted grey with a fine rule to the end of the row and more space above.
- **Linux: updates install themselves.** Like on macOS and Windows, graineo downloads the new version, checks it (signed checksum list, version, processor), replaces its program folder in one step and restarts; if the new version does not start, the previous one is put back. This works when the program folder is writable for you, as with `install.sh` or an unpacked folder; otherwise the notice links to the release page and says why. The menu entry and icon from `install.sh` are refreshed. Linux packages are offered a little after each release, once they are built and signed.
- The left and right side panels stay open or closed across restarts.
- Search in Settings also finds Looks, Camera Defaults and the search model cards.
- Treatment and White Balance have a help card (“?” behind the subheading).
- The shooting info on the photo is easier to read in the dark theme.
- **Lens corrections for many more lenses.** graineo now ships the complete lensfun database (about 1,580 lenses and 1,060 cameras, state of 17 November 2026) instead of an excerpt, and finds lenses for every interchangeable-lens system (Micro Four Thirds, Sony E, Nikon Z/F, Fujifilm X, L-Mount …) even when the camera writes a shorter name, for example “OLYMPUS M.12-40mm F2.8”.
- **Olympus and OM System: the camera's own lens correction is used** (distortion and lateral chromatic aberration from the raw file, following darktable). If the camera already corrected vignetting in the raw data, graineo does not correct it a second time.
- Cameras of other makers start closer to the camera's own brightness (Nikon, Olympus/OM System, Panasonic, Pentax PEF).
- Many more compact cameras with a built-in lens get their lens name in the library (Sony RX, Leica Q, Canon G, Panasonic LX and others).
- The camera's picture setting is now read for Nikon (Picture Control), Olympus/OM System (Picture Mode) and Panasonic (Photo Style).
- **Choose any lens profile by hand.** “Assign …” in the lens corrections now offers every lensfun lens and every locally installed lens profile (LCP), with a search field, also for adapted lenses of another mount.
- **Panasonic raw files use the camera's own distortion correction** (following darktable). Lens names with a teleconverter no longer get a wrong automatic profile.
- **Manual lens corrections.** Distortion and red/blue fringe sliders work with or without a profile.
- **Update lens profiles** (Settings → Lenses) downloads the newest lensfun database only when you click it; “Back to built-in” returns to the shipped one.
- The lens corrections are tidier: the lens on top, the profile in use below it (or why none was found) with a pencil to choose another, the rest folded under Fine Adjustment.
- Photos whose automatic lens profile changes after an update get new previews.
- **Assessment frame** (after ISO 12646): a button next to “Show faces” under the photo (⇧B) shows the photo smaller on neutral mid grey with a white frame; the margin (2/5/10 %) is set in Settings → Develop.
- **Tone equalizer:** dragging a point (or ↑/↓) now takes its two neighbours along by half, for smoother changes; ⌘ moves only the point. Existing edits are unchanged (inspired by Foveonic (H Dot)).
- **Tone curve:** “Auto (Brightness)” and “Auto (RGB)” set the black and white points from the histogram (per channel for RGB, which also removes colour casts). While dragging a point, guide lines and its input → output values are shown.
- Copy, Paste and Reset all settings now sit in a fixed row at the bottom of the editing panels and no longer scroll away.
- Waveform and RGB parade in the dark theme no longer show a black box; the display background follows the theme.
- **Windows: the interface follows the system language.** graineo now reads the display languages of Windows (and `LANGUAGE` on Linux); languages graineo does not offer fall back to English instead of German. A language chosen in the settings stays.
- **Safer start after a system crash.** If the computer restarted while graineo was computing on the graphics card (for example after a blue screen), graineo starts with “Use graphics card” switched off and says so once, with a button to switch it back on. The graphics card warm-up at the start now runs quietly a few seconds later, only when the graphics card is allowed, and is skipped on integrated Intel graphics under Windows.
- **Virtual copies show up where they were made.** A copy made in a collection, the quick collection or “Recently imported” now belongs there too (next to its original), so it can be opened and edited; before, Develop opened the next photo instead (thanks for the report on the DSLR-Forum).
- **Retouch: hide the marks.** An eye button in the Retouch panel (H) hides the spot circles, also while Heal or Clone is active; new spots can still be placed. The circles also step aside while the pointer is off the photo or a slider is dragged.

- Crop & Straighten: at large interface sizes in a small window, the second perspective slider (Horizontal) and the buttons below it could sit out of view. Opening or switching a tool now scrolls its settings into view, and the duplicate "Perspective" subheading is gone.

## 1.5.6 · HDR Photos with Gain Map, HEIC on Windows and Linux, Calmer Panels

- **HDR export with gain map.** A new "HDR Glow" slider with a switch (in Basic) lets highlights shine brighter than white on HDR screens (MacBook Pro, iPhone, recent Android phones, Chrome). JPEG export writes a standard gain map (ISO 21496-1 and the widely used XMP variant); everyone else sees the normal photo, unchanged. HDR merges and photos that already carry a gain map have it switched on automatically.
- Without an HDR screen, the sun button (⇧J) shows which areas will glow and how strongly. On an HDR screen it switches between normal and glowing, also when zoomed in. The histogram extends past white and shows the real values above it.
- **HEIC and HEIF on Windows and Linux.** iPhone photos and 10-bit HEIF open, develop and export directly, with a built-in decoder (no store extensions needed).
- **Calmer panels.** Fewer subheadings and help cards, one small grey switch everywhere, shorter tooltips.
- Dimmed and disabled areas are easier to read in all themes (for example the library while viewing a folder in the light theme).
- Lights out (L) dims in the theme's background colour instead of black.
- Sigma SD9/SD10: photos taken at MED resolution are no longer squeezed; files whose white balance was saved as "Monochrome" open in black and white.
- Sigma Quattro: the "Color Temperature" white balance and LOW resolution are now handled.
- DP Merrill at LOW and MED resolution: optimized black level.

## 1.5.7 · Switched-off Sections Visible, Tidier Switches and Sliders

- **Fix: sliders seemed to have no effect on some photos.** If a panel section (for example Basic) was switched off for a photo, its switch disappeared once all its sliders were back at neutral, so the section stayed off unnoticed. The switch now stays visible while the section is off, and resetting the section switches it back on.
- A switched-off section is clear at a glance: dimmed title with an "OFF" mark; moving a slider in it makes the mark light up briefly.
- Section switches and reset buttons have their own, equally tall click areas; hovering one no longer highlights the other.
- The HDR Glow switch sits right after its name instead of over the value field.
- The value field of every slider no longer reaches into the slider track; the zoom menu no longer overlaps the zoom buttons.

## 1.6.0 · Guided Perspective, Slideshow, Export Beside the Original

### New
- **Guided perspective.** A new "Lines" tool in Crop & Straighten: draw up to four lines along edges that should be vertical or horizontal, or lay a four-corner frame on something rectangular, and the photo is corrected precisely. A loupe helps place the ends, ⇧ snaps to detected edges, "Show margins" shows the whole corrected photo, and the crop can be the largest rectangle or the whole image. Lines stay editable.
- **Slideshow** (⌘↩ or View → Slideshow): sharp at full screen resolution, a calm zoom towards faces or the brightest area, portrait pairs side by side, a background taken from the photo or black, fit or fill the screen. Rate, flag and label while it runs.
- **Export beside the original**, and a custom subfolder name with placeholders (for example `Export/{date:YYYY}`). Exports into a library folder are added to the library and stacked with their original.
- **Straighten with the right mouse button:** drag a line along the horizon in Develop; a plain right-click still opens the menu.
- **Tone equalizer:** "Fit" adjusts the mask to the brightness range of the photo.
- Shortcuts for the two Auto buttons of the tone curve (⇧A, ⌥⇧A); 15 % option for the assessment frame.

### Improved
- **Windows and Linux** show shortcuts as Ctrl, Alt and Shift instead of Mac symbols or the Windows key.
- Export presets remember the destination folder.
- Import suggests the last source folder.
- The area around the photo uses the same color as the rest of the interface in every theme.
- Slider values line up exactly; switches sit next to their names; calmer hover states; visible slider tracks in all themes.
- The frame and faces buttons swapped places.

### Fixed
- Import added deselected subfolders anyway.
- After Auto straightening the crop could not reach the top edge, and moving it near the edge could change its size or format.
- The "neutral highlights" default did not apply to photos with imported edit history.
- Overwriting on export never replaces an original photo anymore, only an earlier export of the same photo.
- Several robustness fixes for unusual or damaged files.

## 1.6.1 · Faster Sigma Decoding, Tones on the Photo, Sturdier Windows

### New
- **Adjust tones on the photo:** press T (or the target button in the tone equalizer) and change the zone under the pointer with the mouse wheel or by dragging up and down; two-finger scrolling still moves the view. When the equalizer graph is out of sight, a small equalizer appears in the corner of the photo. Esc or T ends the mode.
- **The tone equalizer shows where the pixel under the pointer lies:** its zone lights up in the graph, with the exact value in EV.
- **"HDR headroom on automatically"** (Settings → Develop → HDR): every photo with light above white (all raw files, Sigma X3F, floating-point TIFF) starts with HDR headroom on. Photos you switched by hand stay as they are.
- **Choose the graphics card** (Settings → Develop → Performance), and on Windows the graphics API (Vulkan, Direct3D 12, OpenGL).

### Faster
- **Sigma files open faster:** the sensor data are decoded in parallel – Quattro raw data about 3.7× faster, Merrill and DP1s/SD15 about 2–3×, SD9/SD10/SD14 about 7×. Results are bit-identical. Thanks to H Dot and his app Foveonic for the idea of interleaved Huffman decoding.
- **Windows and Linux:** indexing for search ("Best matches") about 70× faster; the package targets newer processors (x86-64-v2) and picks AVX2/FMA versions of the hot loops on processors that have them.

### Improved
- **HDR merges of Sigma brackets:** the exposure step between frames is now measured per sensor layer, which keeps colors steadier in the highlight transition. Existing merges keep their look.
- Info shows the pixel size as the photo stands; "Show in Explorer" / "Show in File Manager" on Windows and Linux.
- Side panels and lists stop hard at the top and bottom instead of bouncing.
- **Changed shortcut:** the toolbar below the photo is now ⇧T (was T).

### Fixed
- **Windows:** no more crashes when the graphics card runs out of memory or is lost; graineo restarts itself after a lost display device; open menus close when the window loses focus; opening a folder from Explorer no longer loads the library on the interface thread.
- Sigma SD9/SD10 photos in MED resolution no longer show a briefly squeezed preview from older versions.

## 1.6.2 · Merrill Skies Without Magenta, Faster Highlight Reconstruction

### Fixed
- **Sigma Merrill:** blown-out skies no longer show bright magenta patches. Affected were photos where the brightest areas were clipped in two sensor layers but not marked as clipped in the third; they now turn neutral like the rest of the highlight. Other photos stay unchanged.
- **Sigma Merrill:** the quick first preview no longer shows a yellow spot in blown-out skies while the full-quality version is still being computed.
- **Restart after a lost graphics device:** the new run now reliably waits until the previous one has ended before it takes the graphics card, and the start log notes how long it waited.

### Faster
- **Sigma Merrill highlight reconstruction** is about three to four times faster on large blown-out areas (e.g., a bright sky: 2.5 s → 0.8 s), with the same result.

## 1.6.3 · Faster Sigma, Film, Bayer/X-Trans and Export

### Faster
- **Sigma Quattro:** the full-quality version is ready about 30% sooner and needs about a third less processor work, so the fans stay quieter.
- **Sigma Merrill and the DP1s/DP2s generation:** the full-quality version is about 15–20% faster.
- **Older Sigma cameras (SD9, SD10, SD14):** their raw data decode about seven times faster, so these photos open sooner.
- **Film simulation:** a full-size image with film renders about twice as fast; slider moves with a film are about 25–30% faster.
- **Bayer and X-Trans raw files:** after the first full-size render, every further slider move (exposure, white balance, tones, color …) refreshes the full-size image about ten times faster (24 MP: about 0.6 s → 0.07 s). The first full-size render is faster too.
- **Export:** JPEG about three times faster, 16-bit PNG about four to five times faster.
- **AI denoise** runs at a lower background priority, so the computer stays quieter while you work.

### Improved
- graineo now uses a single version of its graphics library; the app is about 4 MB smaller.
- Sigma Quattro and film results can differ from 1.6.2 by amounts far below what the eye can see. Sigma photos are computed once more the first time you open them after the update.

## 1.7.0 · New Interface, Process Version 2, Print, New Darkroom

**What's new at a glance:** [PDF (English)](https://github.com/graineo/graineo/releases/download/v1.7.0/graineo-1.7-whats-new-en.pdf) · [PDF (Deutsch)](https://github.com/graineo/graineo/releases/download/v1.7.0/graineo-1.7-whats-new-de.pdf)

<a href="https://github.com/graineo/graineo/releases/download/v1.7.0/graineo-1.7-develop.jpg"><img src="https://github.com/graineo/graineo/releases/download/v1.7.0/graineo-1.7-develop.jpg" width="32%" alt="Develop"></a> <a href="https://github.com/graineo/graineo/releases/download/v1.7.0/graineo-1.7-darkroom.jpg"><img src="https://github.com/graineo/graineo/releases/download/v1.7.0/graineo-1.7-darkroom.jpg" width="32%" alt="Darkroom"></a> <a href="https://github.com/graineo/graineo/releases/download/v1.7.0/graineo-1.7-print-softproof.jpg"><img src="https://github.com/graineo/graineo/releases/download/v1.7.0/graineo-1.7-print-softproof.jpg" width="32%" alt="Print with soft proof"></a>

The biggest overhaul since 1.0.

### New interface
- **Tool rail and panels in one piece:** the rail and the right panel form one surface, the active tool is highlighted, and an arrow collapses and expands each panel. The collapsed left panel stays as a slim column of icons. New header with icon buttons, a toolbar under the photo, an info overlay on the photo (I cycles 1 → 2 → 4 lines → off), and Lights (L) in every view.
- **Panels with areas, sections you can move:** pin and reorder the sections of the Edit panel, drag them into their own area on the left or right (up to two per side), or detach one as a **floating panel** over the softly blurred photo. Every section has a ⋮ menu (reset, help, pin, detach); the Edit header has a ⋮ menu for camera defaults. Panels can be resized; tools are ordered by photo type and color or black & white; Presence is a section of its own.
- **Library redesign:** filter bar, grid cards with a 3:2 image area, a status bar and keyword chips in the info panel.
- **Filmstrip info bar:** stars, flag and quick collection under each thumbnail (⌥⌘I); the filmstrip now shows the selection.
- **Histogram box** with a fixed icon row and an Auto row (white balance, tones, curve, upright); values under the pointer.
- **Mask overlay Off / Auto / Always:** in Auto it shows while you shape the mask (brush, handles, edge sliders) and steps aside while you drag effect sliders, also when zoomed in.
- Changed shortcuts: before/after ⇧V, brush size `,`/`.`, shortcut overview ⌘K, virtual copy ⌘⇧D, filter row ⇧F.

### Image processing
- **Process version 2** for new and unedited photos: new color mixer, color grading, clarity and texture, and a new tone curve for Bayer/X-Trans files (inspired by darktable), computed on the GPU when exporting. **Existing edits look exactly as before**; switch them on request with "Update to current processing" (undoable).
- **New Dehaze** with a **"Protect sky"** slider that spares dense haze and sky. Inspired by Foveonic by H Dot.
- **New Auto (⌘U and Auto in Tone):** stretches the tonal range to the photo's own black and white; underexposed photos are brightened clearly, very dark low-key photos are lifted, well-exposed photos change only a little.
- "Large areas" highlight reconstruction for Bayer/X-Trans, a wide-angle correction tool, "2× upscale" on export, lens profiles for all Foveon cameras.
- Many speed improvements in processing and decoding.

### Print and darkroom
- **Print is its own module:** printer selection that finds the printer driver's profiles automatically and picks the paper profile for glossy or matte, printing with ICC printer profiles, soft proof with paper white and out-of-gamut marking, templates with cells, captions from shooting data, contact sheets.
- **New darkroom,** laid out like Develop: film list on the left, a tool rail with three compartments on the right (Negative, Print, Dodge & burn), border in the Print compartment, grain loupe, paper comparison.

### Import and files
- **Import reworked:** photos always arrive, a folder tree with counts, a switch to pick up new photos in these folders later, and adding only selected photos of a browsed folder to the library.
- **DNG files made from JPEG** (lossless and lossy) open with correct colors; unsupported formats say so instead of "damaged".
- Edits are saved one second after the last change, even if the app crashes; renamed folders keep their edits; object removal now works in two steps (mark, then remove).

### Windows and polish
- Windows: fixed a crash after a long pause in the background; new "No graphics card (software)" option at the end of the automatic graphics fallback.
- Feedback while checking for updates, better contrast in all themes, and many smaller fixes.

## 1.8.0 · Color Grading Wheel, Depth Masks, Linux Without Extras

A release about the everyday feel: a new color grading wheel, depth masks, more control over the panels, and many requests from the forum.

### Panels and sections
- **Solo mode:** one switch for all panels – opening a section closes the others; the clicked header stays where it is.
- **Favorites:** collect single sliders from any section into a Favorites section at the top.
- **Quiet section headers** with a dot for "changed", switches to turn a whole section off, and Auto in the headers of White Balance, Tone Curve and Upright.
- **A sensible default order:** light & tone, color, detail, corrections, effects, calibration. If you never rearranged your panel, you get the new order; your own order is kept.
- **Peek at the before:** hold the eye in the Edit header (or the key left of 1, "^") to see the before; new before source "When opened" shows only this session's changes.
- **Masks card can be pinned:** overlay mode and the mask list stay on top while the tools and sliders below scroll.

### Color and tone
- **Color grading wheel:** one large wheel with shapes (complementary, analogous, triad …) and starting points (teal & orange, warm/cold, sepia, cross); shadows, midtones, highlights and global; the classic three wheels remain in the ⋮ menu. The wheel shows exactly the colors the image receives.
- **Processing 1.8** for new photos: more precise shadows and highlights, softer color ranges in the color mixer, texture on mid-sized detail; color noise reduction keeps brightness for non-Sigma raws. Existing edits look exactly as before.
- **Color band in the color mixer**, adjust colors and white balance directly on the photo (C, W), chart calibration with a color target.

### Masks and effects
- **Depth masks** with soft falloff, **color grading inside masks**, Glow with ⌥ preview, skin smoothing.
- Tools that need a downloadable module (Depth, Sky, Click selection) now ask before they start and explain what they need; failures show as a proper dialog with "Try again".

### Library
- **Series:** calm progress while searching ("12,400 of 42,000 photos"), "Accept all unreviewed …" in one step (undo with one ⌘Z), ⌘↩ takes the suggested best photo, and series can be expanded in the Series view.
- **Auto-advance after flagging** (⌥⌘P), a simpler folder model, large imports no longer stop silently, background work stops cleanly when you quit.
- **Camera defaults for JPEG and HEIC too** (e.g. from a phone): finished images get their own default per camera, separate from the raws of the same camera.
- Very large images (about 134 MP and more) no longer open as a white page on macOS.

### Scopes, crop and export
- Value box in the scopes no longer jumps, parade with one value per column, vectorscope with a compressed scale.
- At 100 % no seam appears at the window edges while dragging Clarity, Texture, Sharpening or Glow.
- Crop applies the remembered format right away and the frame can be moved at once; in the Lines tool the frame handles now work; a crop with borders stays fully reachable.
- **Export with a maximum file size** (e.g. 2 MB for forums and mail), **WebP export**, save a look as LUT.

### Windows and Linux
- **Linux needs no extra packages anymore** (no OpenBLAS); Windows and Linux are no longer "experimental".
- Windows/Linux: exported photos carry the full shooting data like on macOS (lens make, 35 mm focal length, exposure compensation, program, GPS on request); portrait JPEG/PNG/TIFF stand upright.
- Fixed a graphics-device loss on some Windows laptops.
- sd Quattro with manual lenses no longer shows "f/NaN".

### Under the hood
- The panel sections were rebuilt internally, so opening, closing, Solo mode, dragging and the ⋮ menu work the same way in every panel.

## 1.8.1 · Faster Sigma Editing, Natural Shadows & Highlights, Fixes from the Forum

A maintenance release with a lot of speed for Sigma files and many fixes reported in the forum.

### Speed
- **Sigma Merrill edits much faster:** changing noise reduction, Foveon detail or color mode now takes about 0.2 s instead of 0.6–0.8 s; switching back and forth between photos about 0.25 s instead of 0.7–0.9 s. Photos already opened before open about a fifth faster. Results are exactly the same as before.
- **Rotating in the library is instant:** previews are turned instead of developed again – also after a large import, where portrait photos were developed twice.

### Image
- **Shadows and Highlights without halos** (Processing 1.8, raw files other than Sigma): no more dark or bright fringes along edges, e.g. a gray horse in front of a bright sky. 1.8 edits that use Shadows/Highlights may change slightly at edges.
- **Color mixer (Processing 1.8) steadier:** no jumps on tiny differences in the photo, preview and export match. 1.8 edits with the color mixer may change slightly at fine color edges.

### Fixes
- Brush: a new brush is active right away even as the first mask (also gradients); painting over an erased area works again.
- Colors on the photo (C), white balance on the photo (W), waveform, parade and vectorscope now follow rotated and cropped photos.
- Detail graph: the noise curve passes through its points again; Sigma noise sliders show their five fixed steps (0.25, 0.75 instead of "0.2", "0.8"); overlapping points are moved apart.
- Active library filters are visible in every module ("0 of 64 · Filter: Camera ✕") instead of an empty "No photo open".
- Previews after large imports: grid thumbnails come before offline copies, the remaining count is correct.
- Search models download again on macOS.
- Import with "Move": originals go to the Trash only after their copies are in the library.
- Windows export: metadata and file names are correct even when another program briefly opens the fresh file.
- Graphics drivers that silently drop work no longer lead to wrong images; graineo recomputes on the processor.
- Linux: NVK on older NVIDIA cards is avoided when another GPU is present.
- Processing can be switched to 1.8 from an icon in the Edit header.

## 1.9.0 · Import in the Background, Best Photos, RAW+JPEG Pairs

### Import
- **Import keeps running in the background.** Close the window and carry on; photos appear in the library as they arrive. Progress is in the header; pause, resume, cancel and queue further imports in the activity list.
- **Interruptions are handled:** memory card pulled, NAS gone, camera off or graineo quit – the import carries on later where it stopped.
- **Memory cards that are already imported are recognized almost at once.**
- **Moving is safer:** originals go to the Trash only after the copy has been verified and entered in the library.
- **Folder pattern by date**, e.g. `{YYYY}/{MM}`, with a preview of the target path. New Creator field.

### Library
- **Best Photos:** sorts the selection or view by aesthetics, with Top 20, Top 50 and "per series". Three scorers: Personal (learns from your own stars and flags), General and TOPIQ (optional modules).
- **Aesthetics** also as a sort order, a filter, on the thumbnail and in the search (`aesthetic:>=80`).
- **RAW+JPEG pairs:** a pair is one thumbnail and shows either the RAW or the camera JPEG (⌥R). Ratings and keywords apply to the pair; delete and move take both files. Export chooses the version.
- **Choose your metadata fields:** ready-made sets or your own list, including creator, copyright, title, description and IPTC location. Title, description, creator and copyright can be edited in place, for several photos at once, and go into the export.
- **Sort and filter from the filmstrip,** in every module.
- **Disk space at a glance** (Settings → Storage): size per kind of data, with "Clear". The cache limit now defaults to "Auto" (10 % of the drive, 5–50 GB) instead of unlimited; a size you chose yourself is kept.
- Exposure compensation in the metadata; ⇧-click on an Auto button runs all four Auto functions.

### Image
- **Processing 1.9** for new edits: Shadows and Highlights keep fine texture in grass and foliage. Nikon raws start closer to the camera's JPEG. Existing edits stay unchanged and can be switched.
- **Sigma Merrill:** 16-bit exports with much finer tonal steps.
- **X-Trans:** false-color suppression is the same on screen and in the export.
- **Your own camera profiles (DCP) on every system** (Settings → Develop).
- **Canon EOS R1** is supported.
- "Amount" in Detail is now called "Sharpening".

### Speed
- **Sigma Merrill** shows its first image noticeably sooner.
- **Sigma Quattro:** full quality noticeably sooner, most of all at high ISO.

### Interface
- **Clicking the photo remembers your zoom level;** a second click fits again.
- When loading takes longer than two seconds, a line next to the spinner says what graineo is waiting for.
- Stars have more contrast.
- **Windows and Linux:** the menu sits behind a ☰ button; colors are converted to the display's profile and are no longer oversaturated on wide-gamut monitors.

### Windows and Linux
- Very large images (around 200 MP) need far less memory.
- Linux reads TIFF; new HEIC decoder.

### Background work
- Library sync resumes where it stopped after an interruption.
- On battery, mass work pauses automatically; a button in the activity list finishes it anyway.

### Safety
- The library is converted at first start, with a backup beforehand. **1.8 cannot open the converted library.**
- "Move to …" between drives puts the source in the Trash instead of deleting it.
- Security fixes.

### Fixes
- Returning to a photo could hang for up to 40 seconds.
- After removing folders, opening a photo could briefly show a different one.
- Flags in a browsed folder disappeared after a while.
- Import sometimes stored the size of the preview instead of the photo; existing libraries are repaired once.
- Photos dropped on the Dock icon while graineo was not running were lost.
- Dialogs never grow taller than the window.
- Damaged TIFF files no longer hold up previews.
- Export presets remember "Limit file size".
- Windows: "View with graineo" selected the wrong photo; "Report a Problem …" opens the browser again.

## 1.9.1 · Smoother on Modest Computers, Auto Sync, Copy Metadata, Full IPTC

A maintenance release: graineo now adapts to the computer it runs on, plus several new features.

### Computers of every size
- **graineo adapts to the computer.** On modest computers, zooming in computes only the visible part; large JPEGs open at a reduced size first and get an intermediate step at ½; the rest of a zoomed photo is computed while idle on mains power. Fast computers are unchanged.
- **Graphics card failures are handled.** A card that drops out or takes too long is opened again and the work is repeated; only after repeated failures does graineo switch to the integrated graphics or the processor. The memory budget now comes from the card itself.
- **Changing the graphics interface (Windows, Linux) is safe:** after the restart graineo asks whether the picture is fine and goes back by itself after 15 s without an answer. Holding ⇧ at start resets it to Automatic.
- **JPEG, HEIC and other finished images start neutral,** like the file: no extra noise reduction or lens correction, which also makes their export faster. HDR gain maps are only written when the photo has HDR data.
- A calmer progress indicator: the spinner appears only after 2 s (or always, if you prefer).

### Library
- **Copy and paste metadata** (⌥⌘C / ⌥⌘V, also from the Info header): choose the fields, empty fields are skipped; "Copy keywords" in the keyword menu.
- **Full IPTC** core and extension fields, with a field search; **sort by any text field**, e.g. city or creator.
- **Name your color labels**, or use the "Workflow" set.
- **Viewed folders** keep ratings, labels and keywords in the XMP sidecar, with undo.
- Keyword chips wrap in the Detail panel; multi-line fields (⌘↩ applies).
- The slideshow skips videos.
- The "More tools" menu shows shortcuts.

### Edit and export
- **Auto sync** (Develop, ⌥⇧⌘A): with several photos selected, every change to the open photo goes to all of them – only the values you changed; crop and masks stay with the open photo, one ⌘Z undoes it on all.
- **Crop: 4:3 and your own aspect ratios.**
- **Export size:** "Width & height" is now a fixed box, "Dimensions" turns with the photo (as before).
- **Detail:** the curve is optional (⋮ → "Show curve"); new installations start with sliders.
- **Compare:** hover the sharpness bars to see where the sharpness was measured (⇧K for all photos).

### Fixes
- The FILTER button no longer overlaps the view buttons in a narrow window; "Clear all filters" sits right after it.
- Lower memory use for Sigma Merrill photos.

## 1.9.2 · Sigma Highlights, Saturated Colors, ⌥ Previews, Faster Export

A maintenance release with previews that show where a slider works, faster export of large photos, and many fixes.

### Image
- **Sigma Merrill: no more pink highlights.** Bright skin, clouds or sand in strong sunlight could turn pink over large areas; the pink fringes around small specular highlights are gone as well. Affected photos are computed again the next time they are opened.
- **Sigma Quattro: bright areas keep their color.** A light sky no longer turns neutral gray; saturated sensor layers are detected more reliably.
- **Very saturated colors on the Mac display:** no more dark fringes, dark pixels or blotches around strongly saturated colors, e.g. on a bright blue label. Colors beyond what the display can show are brought to its edge smoothly; wide-gamut exports are treated the same way.
- Raw files from other cameras: implausible camera values (white balance, white level) are caught instead of producing a broken image.

### Edit
- **Hold ⌥ while dragging to see where a slider works:** Exposure, Highlights and Whites show the clipped areas, Shadows and Blacks the blocked shadows, Sharpening and Radius a grayscale view, Masking the edge mask, Noise threshold the details above the threshold. ⌥ still adjusts finely at the same time. Bloom shows its preview from Favorites, too.
- **Crop: aspect ratio as a menu** ("Format 3:2 ▾") with orientation and lock beside it. Type your own ratio and the frame follows; "Save as ratio" adds it to the list. ⌥ while dragging an edge loosens a fixed ratio for that drag.
- **Guided perspective: move a whole line** by dragging between its end points.
- **Esc goes back one step at a time:** it first ends Before/After, the loupe, the measuring spot or the camera JPEG reference, then returns to the grid.
- Compare: with "When opened" and nothing changed yet, the left side shows the default rendering instead of two identical halves.

### Export
- **Large photos export much faster on graphics cards with little memory:** look and geometry stay on the card, piece by piece, and JPEGs and other finished images are now processed on the card too, even when they do not fit as a whole.
- **Batch export overlaps its steps:** while one photo is encoded and written, the next one is already developed – noticeably faster for series of large photos.
- **HDR gain maps** take about half the time for large photos.
- macOS: Ultra HDR JPEGs with a color gain map are recognized as HDR.
- After syncing settings to several photos, their thumbnails update sooner.

### Library
- **XMP sidecars for other programs** (optional, Settings → Library): color labels are written as "Red", "Yellow" …, rejected photos as rating −1, and a new switch also writes the develop settings of raw files as Camera Raw settings that other raw converters can read. Values written by other programs are never overwritten.
- Sorting by "More fields …" opens the field list again.

### Fixes
- Export works in the Print module.
- Darkroom: the left panel can be opened again after collapsing it.
- No more false "not responding" reports for an idle or minimized window; a window that missed a redraw wakes itself up. Updated graphics layer (wgpu 31) with fixes for rare hangs and crashes in graphics drivers.

## 1.9.3 · Activity List, Best Photos Without Hangs, Fill Light for All Photos, AI on the Graphics Card

A maintenance release with a clearer activity list, faster AI features on the graphics card, Fill Light for every photo and many fixes.

### Image
- **Fill Light for all photos:** the Fill Light slider is now available for Bayer, X-Trans, DNG, JPEG, HEIC, TIFF and PNG as well, in the Tone section below Blacks. It brightens dark areas next to bright ones (backlight, interiors with a window) and leaves the highlights alone; minus darkens the same areas gently. Preview, zoomed view and export compute the same result.
- **Sigma Merrill and Quattro: new noise reduction method "Wavelet"** next to "Classic", with separate luminance and color strength. It also removes sensor stripes and single hot pixels and runs on the graphics card for large images.
- **Noise profiles per camera and ISO:** for photos where noise is hard to measure (dense foliage, grass), noise reduction uses what graineo has learned from other photos of the same camera and ISO.
- **AI noise reduction on the graphics card:** considerably faster where a suitable graphics card is available; falls back to the processor otherwise.

### Masks and Retouching
- **Scene masks (optional module):** vegetation, water, mountains, ground, buildings, vehicles and clothing can be selected automatically in "New mask". The model is a separate download for non-commercial use and is only loaded after you confirm.
- **Heal and remove objects:** large areas are filled in a fraction of a second, each further spot no longer takes longer than the one before, and undo/redo does not recompute. Healing picks its source by image content.
- Click selection, depth and object removal keep their models loaded instead of reading them again on every use.

### Library
- **Best Photos no longer hangs** with very large libraries; scoring runs in the activity list and can be paused. Aesthetic scoring (TOPIQ) uses the graphics card and several photos at once.
- **New activity list:** compact rows with a short name, a count and a thin progress bar. Activities are always reachable (⌥⌘A, an icon in the top bar), and a button pauses background work while imports, export and the photo you are looking at keep running.
- **File → Recently Viewed:** the last folders opened with "View folder" are one click away.
- **Adding very large folder trees** shows progress right away and no longer does the same work twice.
- Multi-line descriptions from XMP with encoded line breaks are read correctly.
- The left panel remembers open/closed per view; the darkroom remembers its film list.

### Edit and Export
- **Export: "Afterwards"** – do nothing, show the folder, or open the exported photos with another program.
- **Crop:** the panel is reorganized; guide lines are named V1, V2, H1, H2 (at most two per direction); "Quad" works on the first click; ⌘ lets the frame extend beyond the image.
- **Dialogs:** ↩ triggers the default button.
- Long names in lists show the full text on hover.
- Sigma editing with many sections no longer waits silently: a spinner appears, and more of the Sigma output runs on the graphics card.

### Windows and Linux
- **Menu behind ☰:** no more cut-off commands, "Quit graineo" directly in the menu, shortcuts written as "Ctrl+⇧+E".
- **Large interface scaling:** no more text running out of panels or windows.
- **Graphics cards with little memory:** no cascade of errors when memory runs short; the card recovers.

### Fixes
- Print: the footer of the right panel is clearly separated from the filmstrip.
- Updated translations.

## 1.10.0 · Tool Rails on Both Sides, New Import and Export, History, Film Lab, Foveon 2003

A feature release: a reorganized interface with tools on both sides, redesigned import and export windows, a history of edits, imports and exports, and ratings and labels from other programs.

### Interface
- **Tool rails on both sides:** drag tools between the left and right rail or move them from the context menu; each view remembers its layout and open panels. All areas share one panel width per side, so nothing jumps when you switch.
- **No top bar:** Photos, Look, Film Lab and Print are reached from the left rail; menus and shortcuts stay. Narrow windows no longer collapse panels on their own.
- **The darkroom is now called Film Lab.** Recipes sit in the PRINT panel; the film strip above the photo is gone.
- **Look panel:** films grouped by maker with short names, a list by default (large or small tiles on request), presets in the same panel, hover preview and compare in the list as well.
- **New HISTORY panel:** edits of the photo, imports and exports in one place; a click shows the photos of a run.
- **Activity panel** (⌥⌘A) for running and finished work; exports can be cancelled there.
- **"AUTO" below the histogram is a button** (right-click picks which autos it applies); "Auto" in white balance, tone, curve and perspective shows whether it is in effect.
- **Mask overlay "While painting":** red only while you paint.

### Import
- **New import window:** the source in the header, photos grouped by day, the mode and one expandable row per group on the right.
- **Import by camera:** folder patterns with `{Sensor}`, `{Camera}`, `{Make}` and `{Serial}`, a table of camera names in Settings, and import templates.
- **Ratings and labels from other programs:** Capture One catalogs (stars, colors, variants, keywords) and sidecar files of other programs (darktable `NAME.EXT.xmp`, Nikon "rejected"). Foreign labels are kept as they are, and other programs' sidecar files are left untouched.

### Export
- **New export window** with templates, recent and favorite destinations, a realistic size estimate, and "Replace if changed" for repeated exports into the same folder.
- **Export queue:** a second export waits instead of being refused, and the queue can be paused. Quitting during an export asks first.
- **Export with previous settings** (⌥⇧⌘E) without opening the window.
- Exporting next to the original never overwrites someone else's file; DNG files no longer contain the serial number with "None" and "Shooting data".

### Image
- **New look "Foveon 2003"** for all Foveon cameras: warmer, with stronger color separation in reds, violets and greens.
- **Raising Blacks no longer produces colored specks at high ISO,** in local adjustments as well.

### Library
- **Lens names** for all raw files and Sigma X3F (Pentax and Ricoh too), consistent camera names; existing photos are updated once in the background.
- **File type filter:** RAW · JPEG · Other · All. Numeric filters list only values that have photos.
- A viewed folder stays reachable from "All Photos"; turning off Apple Photos asks whether to hide or remove its photos.
- Faster TIFF previews on other drives.
- "Rebuild" keeps your edits and makes a backup first.

### Print
- Free picture size (for example one photo at 18 × 24 cm); portrait or landscape follows the photo.

### Windows
- Deleting rejected photos no longer fails with "Some operations were aborted".

### Security
- Catalog reading hardened and stricter permissions on created files; a damaged settings file is reported instead of silently reset.

## 1.10.1 · Calmer Background Work, Viewing or Adding Folders, "As Shot" Crop

A fix and polish release.

### Library
- **Opening a folder asks once:** view it or add it to the library. The answer can be remembered (Settings → Library). The "View folder" card stays until you close it with ✕, and a click on a folder that is not yet in the library shows its photos including subfolders. The folder symbol in the SOURCE header opens "View folder" without an import.
- **Offline copies for other drives can be turned off;** existing copies are kept, small previews are still made.
- **"RAW + JPEG duplicates" appears by itself after an import,** without a restart.
- **Lens names** are read after the update in small, pausable steps; the activity list shows the progress. Lens profiles updated to lensfun of 7 December 2026 (1,582 lenses, 1,063 cameras; new among others Sigma 85 mm F1.4 DG HSM Art, Pergear 35 mm f/1.4).

### Interface
- **"AUTO" under the histogram applies all the automatics you chose with one click,** not only the first one.
- **Activity list:** finished messages are calmer (equal ones are merged, times are coarser, "Clear" sits in the menu), follow a later language change, and in narrow panels the name of a task stays readable; large numbers get thousands separators.
- **Rails:** open and collapsed panels are marked with a soft transition.
- **History:** date and name keep separate columns in English too.
- The series view and time values stay calmer in everyday use.

### Image
- **Highlights lowered keep bright objects in shape:** a white shoe, a cloud or a white wall is darkened evenly as a whole and keeps its shading, instead of turning grey in the middle while its edges stay white.
- **Crop format "As shot"** for Sigma files: sets the frame the camera chose.
- **"Auto" in the TONE panel now moves the sliders** (exposure, contrast, highlights, shadows, whites, blacks, plus vibrance/saturation) instead of setting a point curve; flat photos are still spread, with highlights rolling off softly. The message names the sliders it moved, and its check mark stays on as long as the values hold.
- **Whites and Blacks for Sigma files:** they set the white and black point of the tone curve.
- **Tone curve "Auto (Stretch)"** (formerly "Auto (Brightness)") keeps the levels stretch as a curve.
- **AI denoise** starts with a strength that fits the ISO; existing edits are kept.

## 1.11.0 · Jump Bar, Depth Mask with Eyedropper, One Preview Store, Softer Tri-X

Previews move to a single store on first start, the grid gets a jump bar for every sort order, and the depth mask learns an eyedropper. Please read "Updating" at the end.

### Library
- **Import progress:** after you start an import, the window turns into a small progress view with a bar, the count and the current file; "In background" closes it, a ring on the import symbol shows the import is still running and brings the view back.
- **Import window:** select with the keyboard like in the grid (⌘A, arrow keys, Space, ⇧-arrow, ⇧-click, Select none) and drag a rectangle over photos.
- **Import from a USB-connected camera (PTP/MTP):** cameras that do not appear as a drive are listed next to your cards; photos are copied and verified, nothing on the camera is changed.
- **Jump bar for every sort order:** the strip on the right of the grid now works with any sorting. By capture date it shows months as before; by name the initial letters (A–Z, "0–9", "#") or, for camera files that all start alike, prefix and number block ("IMG_0000–0999"); by stars from five stars down to "no stars"; by aesthetic score in the bands of that column; by a text field (city, country, camera, lens, photographer …) one mark per value. Hovering shows a label with the group name.
- **Group dividers in the grid:** a thin line with the group name (month and year, letter, stars …) above each group; photos without a capture date form "No Date". The switch in the grid options is now called "Dividers". Arrow keys jump across dividers within the same column.
- **Sorting in the filter header:** the sort order sits in the top row of the filter block, so it stays visible when FILTER is collapsed. In a narrow centre it shrinks to an arrow with the order in its tooltip.
- **Calmer grid:** photos whose capture time is read with the preview are sorted into place after each batch, tiles have more room (title, photo and stars), and during a long import the grid re-sorts only every few seconds.
- **One preview store:** every photo, virtual copies included, has one small developed preview for the grid and placeholders and, for photos on other drives, one large offline copy. Previews can all be rebuilt, so a size limit may remove them and they come back; previews of photos whose original is not reachable are kept.
- **Preview size:** choose 512, 1024 or 1280 px in Settings (default 1280). Offline copies have their own size limit.
- **Storage overview:** counted categories appear sooner while others follow in the background, old values stay until a category is counted again, and counting large preview folders on macOS is several times faster.

### Interface
- **Navigator shortcut:** ⇧N turns the navigator (the small overview at the bottom right of a zoomed photo) on or off, the same as View → Navigator on Zoom.
- **Grid menu in the bottom bar:** one "Grid" button opens a menu with the jump bar and the group headings as labelled switches with short descriptions and keyboard shortcuts (⌥J, ⌥H), also in the View menu.
- **Depth mask:** a depth histogram above the "Near – Far" band, an eyedropper that sets "Near" with the first click on the photo and "Far" with the second, and a choice "Off · Slice · Map" (the slice darkens everything outside the range and follows the handles instantly).
- **Depth runs on the graphics card** and falls back to the processor when the card is unavailable or turned off.
- **Recipes remember their origin:** the recipe applied to a photo is stored with its settings. After you change a value, "changed" stays in the PRINT header, also after a restart, and appears on the recipe it came from. Your own recipe can be overwritten with the photo's film values (⋮ → "Update …", with confirmation; ⌘Z brings the old recipe back). "+ Save as recipe" sits in the PRINT header.
- **Look returns to the photo:** "Look" in the left rail always leads back to the single photo in Photos, with the edit tools on the right and the Look panel on the left, also from the Film Lab and from Print.
- **One mark in the rail:** the active dot gets exactly one mark, whether the left panel is open or collapsed.
- **Tidier panels:** selection rows and single secondary buttons at the top of a card span the full width, in line with the menus and lists below; duplicated texts are gone.
- **Scroll bars fade out:** in side panels and embedded lists they appear only when you hover, scroll or drag; the grid bar stays visible.
- **The TONE panel is one shared module** for Sigma files, other raw files and finished images: the same sliders and the same reset everywhere.

### Image
- **Black-and-white films switch the treatment:** choosing a black-and-white film such as Tri-X sets the treatment to "Black & white"; going back to a colour film sets "Colour". Film names are short and equal everywhere; the grain format starts at 35 mm for newly chosen films.
- **Softer Tri-X 400 and HP5 Plus,** closer to the data sheets: Tri-X develops 7 minutes instead of 9, paper grade 2 instead of 3, HP5 without brightened print. Zone III stays visible and grain shows in the shadows. The former hard look is available as the recipe "Tri-X 400 · hard reportage" (push +1, coarse grain, burned highlights); new is "Tri-X 400 · long scale" (6 minutes, grade 1).
- **Kodachrome 25 and 64** are punchier and warmer: more contrast and denser shadows after the curves of the Kodak data sheet, richer yellows and oranges.
- **Grain menu:** with a film active, the Grain group in Effects shows the film grain (amount, size, roughness, format) instead of a second grain on top.
- **Highlights and Shadows for Foveon colour photos** act at the ends of the range like with other raw files: Highlights −1 darkens bright areas by more than 10 L* and leaves mid-grey alone, Shadows +1 lifts dark areas by about 9 L*. New edits use "Image processing 1.11"; existing edits stay unchanged until you choose "Switch to image processing 1.11".
- **Sharpening without speckles in saturated colours:** the fine-detail slider no longer produces coloured speckles in strong red or blue, and colour noise reduction no longer amplifies noise in deep saturated blue. Grey, skin and pastels are unchanged.
- **Histogram dragging** in raw photos uses the same limits as the sliders (exposure up to ±5, highlights and shadows up to ±100 %).
- **SD1 Merrill:** a greenish cast on one side of certain shots is fixed.

### Other
- **Edited photos open cleanly:** opening an edited photo shows a loading spinner and then the edit, instead of briefly showing the original.
- **Backups:** a backup destination on a drive under /Volumes is recognised as reachable, and nothing is created under a missing drive; after an update only the newest pre-migration backup is kept, compressed.
- **Housekeeping and hardening:** reports and move logs no longer grow without limit, files are written safely, settings and sidecar files are read up to a size limit, and the time bar no longer crashes in very small windows.

### Updating
- **Previews are moved on first start.** graineo moves your existing previews into the new store in the background, with a pause button. Nothing is recalculated, old files are removed only after the new ones have been checked, and quitting in the middle does no harm. Library, edits and originals are not touched.
- **Previews of edited photos are rebuilt.** The small preview is now 1280 px by default, so previews of edited photos are re-developed in the background at low priority. Until then the grid may show the earlier look of photos with Tri-X, HP5, Kodachrome, a film with effect grain, or strongly saturated colours with sharpening or colour noise reduction.
- **Film and effect grain:** with a film active, the grain of the film applies; an additionally set effect grain has no effect. The value stays stored.
- **Looks changed:** photos with Tri-X 400, HP5 Plus, Kodachrome 25 or 64 at the default look a little different; sharpening or clarity in very saturated colours can look slightly different, too.
- **Going back to 1.10.1 is possible.** The library stays compatible. 1.10.1 does not know the new preview store, so offline copies of photos on drives that are not connected are not shown there until the drive is back. Edits that use the recipe of origin or "film grain off" are shown as "edit from a newer version" in 1.10.1 and are not overwritten.
- **Viewing a backup** no longer tidies previews or offline copies.

## 1.11.1 · Metadata from the Photo File, Tidier Storage

### Library
- **RAW+JPEG pairs:** metadata embedded in a JPEG (XMP and IPTC, also in TIFF and DNG) is now read. Before, graineo read only the RAW's `.xmp` file, so a newer state stored in the JPEG was lost. The RAW keeps the pair's rating and keywords; empty text fields of the RAW are filled from the JPEG, never overwritten.
- **Keywords, stars and labels from the file:** they are taken over when photos are added. A camera default of 0 stars or an empty keyword list never clears anything.
- **New choice "Source":** Newer (default) · Photo · XMP file, in the import window (Metadata, "More …"), when you read sidecar files again in Settings, and in "Re-read metadata". With Photo or XMP file the chosen source wins for everything you did not change in graineo; your own edits always stay.
- **Faster:** reading sidecar files for 20,000 JPEGs with XMP takes 4.4 s instead of 82.5 s.

### Storage
- **Tidier Settings → Storage:** "Large previews" and "Developed previews" are gone, Foveon and HDR intermediates are one line "Intermediates", and "Fingerprints, faces" is now "System data".
- **Regenerate previews** now removes all previews and offline copies of reachable photos, edited ones included, and rebuilds them in the background. Photos on drives that are not connected keep theirs.
- **Clearing offline copies** has a checkbox "Also copies of drives that are not connected" (off by default, with a warning). The old confirmation text was wrong.
- **Fixed:** the cache limit could trim offline copies of photos on connected drives. Offline copies of photos on other drives are never touched by it; slideshow images of photos on this Mac count toward the cache limit.
- **Foveon intermediates** no longer have a fixed 20 GB limit; they stay within their share of the cache limit and stop growing when free disk space gets low.
- **Help:** a new page "Where graineo keeps files", and the pages on import, grid and storage are up to date in all five languages.

### Updating
- **Existing libraries:** your edits and originals are not touched. graineo adds a small table and an index to the library on first start; 1.11.0 can still open it.
- **Older copy imports:** to correct photos that were imported by copying with an older version, use Settings → Library → "Read sidecar files …" and pick the source.
- **Not changed:** a label removed in the source catalog stays in graineo; ratings made before 1.11.1 and edited afterwards count as "from the file" with "Photo" or "XMP file".

## 1.12.0 · Metadata in JPEG Files, Custom Order with Chapters, Snapshots, Watermarks, Cache on Any Drive

### Library
- **Write metadata to JPEG files (option, off by default):** Settings → Library → Edits → "Write metadata to JPEG files". Stars, label, keywords, title, description, creator, rights and location are then also stored as XMP and IPTC in the JPEG itself, so other programs read them there. Only these two blocks of the file change; image data, EXIF and colour profile stay byte for byte. graineo writes a new version next to the file, checks it and only then replaces the file in one step. A file that is read-only, damaged or was changed by another program meanwhile is left alone and listed under "Metadata not written". RAW, TIFF, HEIC and other formats are never written to. On macOS, Windows (NTFS) and Linux.
- **Custom order in collections:** in a collection and the quick collection you drag photos into your own order right in the grid (insertion line, several photos as a block, ⌘← / ⌘→, every step can be undone). "Start Chapter Here" splits the order into chapters with headings; photos can be put aside without leaving the collection. Slideshow, print and export follow the order shown.
- **ARRANGE panel:** the right rail has a panel for collections in custom order: chapters as a list with thumbnails (click jumps, drag reorders), the "Aside" tray, and the switch for the Story Band.
- **File type filter:** RAW, JPEG and Other can be switched on and off separately, in any mix.
- **Keywords:** a parent keyword can be left out of the export while its children are still exported ("Do not export" → "With everything below" off).
- **Search model page:** Settings → Search says in one sentence how the search works, there is always exactly one model ("Fast" or "Best results"), and a bar shows progress and remaining time when you switch.
- **Search by meaning checks itself:** an empty result names the reason. A self-test (on demand or after an empty search, never on a schedule) checks the whole chain and repairs derived data where it can; "Compute again" rebuilds the image vectors.
- **Cache in a place of your choice:** Settings → Storage → "Place" decides where previews, offline copies and intermediates go, for example a large external drive. "Move" copies the existing cache, checks it, switches and then removes the old one; it runs quietly, can be paused, and survives quitting. If the drive is missing, graineo carries on without the cache and continues when it is back.
- **Slideshow on a second screen (macOS):** "Slideshow on …" in a photo's menu runs the show full screen on another display or an Apple TV used as a separate display; the main window stays free and shows a small remote control.

### Develop
- **Snapshots:** named edit states per photo and virtual copy, at the top of the History panel. Hovering shows the state in the photo, a click applies it (one undo step); they can be compared, replaced or saved as a version, and they stay when the history is cleared. ⇧Y creates one.
- **Grain without a film:** Edit → Effects → Grain has a "Type": "Film" (default for new edits) computes real silver grain, neutral and strongest in the midtones; "Digital" is the former grain. Grain size is tied to the whole image, so preview, 100 % view and every export size match. Existing edits stay "Digital" and unchanged.
- **Masks and retouching are faster:** unchanged masks are not recomputed on every slider step, and masks and spots now run on the graphics card together with the rest of the image.
- **Pasted masks fill themselves:** a subject, people, sky, scene or depth mask pasted or synced to other photos is computed quietly in the background and before an export, instead of only when you open each photo.
- **New sky model:** no false sky on photos without sky, and about three times as fast. It is a module of about 96 MB, loaded on first use after asking.
- **Full view:** F shows only the photo on black, without panels; F again brings them back. The window stays as it is. ⌥⇧F also goes full screen (F11 on Windows and Linux).
- **AUTO:** ⌥A or a middle click on the photo applies the automatic adjustments chosen under "AUTO".
- **Colour harmony:** the colour wheel now has the same orientation as the vectorscope.
- **Sigma Quattro:** noise reduction and its sliders now work from ISO 100 (an optimisation; results from ISO 400 up are unchanged).

### Export
- **Watermark:** a new group in the export window. Text with placeholders (©, year, creator, file name, title, date, camera) or an image, at one of nine positions, sized relative to the short edge, with opacity; under "More …" font, colour, shadow, rotation and tiling for proofs. The preview shows it at once; presets can be saved, and each export template remembers its watermark.
- **Safer "Overwrite":** in a folder outside the library, graineo only replaces files that an earlier graineo export wrote there and that are unchanged since. A foreign file with the same name stays; the new file gets a free name.
- **"Replace if changed"** now also notices a changed output size, resize filter, output sharpening and watermark text.

### Interface
- **Quieter dialogs and status lines:** explanatory and reassuring sentences are gone; consequences for files and data are still stated.
- **Keyboard:** keys now act only where they are visible. Shortcuts of the Photos area no longer work unseen in Print, the slideshow, the Film Lab or behind Settings; while typing, ⌘Z belongs to the text field; letter shortcuts follow the key's label on non-US keyboards. Home, End, Page Up and Page Down work in the grid and the filmstrip.
- **Trackpad scrolling on Windows and Linux** continues after you let go and slows down gently.
- **Locked controls** show the reason in a tooltip.

### Fixed
- **Import with "Move" into the source's own folder** put the originals into the trash. Nothing is disposed of any more when the "copy" is the original itself.
- **RAW+JPEG:** a stitched panorama or other JPEG that merely shares a RAW's name is no longer treated as its camera JPEG (hidden, moved or deleted along with it).
- **Folder move:** quitting at one particular moment could make all photos of a subfolder appear missing after the next start.
- **Search by meaning** found nothing for a subject that fills the whole library; image vectors are no longer thrown away and rebuilt at every start when many were unusable.
- **After adding a folder,** camera data and the texts from the files appear within seconds instead of minutes, and your own changes (stars, pasted metadata) apply at once while background work is writing.
- **Hangs:** the single view could stall for up to 10 s, and Settings → Library could freeze the window on Windows.
- **Previews** were recomputed after start with a large library or a slow drive although they existed.
- **Fujifilm X-Trans on macOS 27.2.1:** some RAF files came out invalid from the system decoder; graineo now falls back to the previous decoder version.
- **Crop** always shows the aspect ratio the frame really has; the "More tools" menu under the photo opens again; shortcut texts in tooltips on Windows and Linux had a "+" too many.
- Texts that appeared in German in the English, French, Spanish and Japanese interface are translated.

### Updating
- **"Write metadata to JPEG files" changes your JPEG files** once you switch it on (it is off by default and asks first with the number of files). Only the XMP and IPTC blocks are replaced. The file's modification date changes, so other programs may report changed metadata, and JPEGs then no longer get a sidecar file.
- **"Replace if changed":** photos exported with an earlier version count as changed once and are written again at the next export.
- **"Overwrite" in a folder of your choice:** graineo does not recognise exports made by 1.11.1 or older as its own, so the first export over them creates "Name-2" once.
- **Sigma Quattro, ISO 100–320:** older edits in which the luminance, colour or detail noise sliders were moved look different, because the sliders had no effect there before and now do. Reset or readjust them if needed.
- **Sigma Merrill:** the stored intermediates are rebuilt once.
- **Lights out** (L) is no longer remembered across a restart; graineo always starts with the lights on.
- **Keys:** F now shows only the photo and no longer switches to system full screen (that is ⌥⇧F; F11 on Windows and Linux). ⇧Y creates a snapshot. Esc closes only the topmost layer. The Sensor rail button no longer shows M; M remains the measuring field.
- **Going back to 1.11.1 is not recommended:** it does not know custom orders, snapshots, the new keyword export mark or the "Film" grain type.

## 1.12.1 · Sharp When Fitted, No Jump When Browsing, Your Work Comes First

### Improved
- **Sharp when fitted:** on high-resolution screens and with cropped photos, graineo now shows the full detail without zooming in.
- **Opening and browsing without a jump:** the preview blends softly into the finished photo, and photos you have just looked at are back at once.
- **Editing several photos:** auto sync, “Relative” or “Equal” and “Apply” now work the same in the grid and in the single view.
- **Your work comes first:** exporting, importing, moving and printing no longer wait for background work. Every background task can be paused on its own under Activity.
- **Contact sheets** and PDFs with many photos need less than half the computing time in our test.
- **Lens names and shooting data** are recognized for more cameras, among them older models from Canon, Olympus, Panasonic, Pentax and Sigma.
- **Smaller additions:** the filmstrip shows the position of the photo (“232 / 928”), previews can be stored at 2048 px, and touchpad scrolling on Linux and Windows can be stopped.

### Fixed
- Thumbnails in the grid could flicker when many photos were visible.
- Some older Leica and Panasonic cameras, such as the Digilux 3, showed single colored dots.
- Circles of the retouch tool stayed on the photo after switching to another tool.
- JPEG, HEIC and TIFF photos could be marked as edited although they were not.
- Quick steps in a custom order could get lost, and the state before restoring a backup could not be brought back.

## 1.12.2 · Correct Colors for More Cameras, Better Black & White for Sigma

A small update: it corrects wrong colors on a few cameras and improves shadows and highlights in Sigma photos.

### Improved
- **Sigma, black & white:** Shadows and Highlights now work as finely as in color. Raised shadows no longer put a gray veil over the photo.
- **Sigma, raised shadows:** small bright spots such as reflections on wet pavement keep their contrast.
- **Filters:** the active photo stays in view when you set or clear a filter, and keywords are listed alphabetically.

### Fixed
- **Phase One IQ150, IQ3 100MP, IQ3 100MP Trichromatic and Leaf Credo 50:** colors were shifted, for example orange to pink.
- **Nikon Coolpix P330:** photos looked milky with a purple cast.
- **Olympus SP-570UZ:** wrong color values.
- **DNG files with their own camera calibration,** such as those of Google Pixel phones, are read more accurately.
- **Keyword filter with RAW+JPEG shown separately** now finds both files of a pair.
- **Editing several photos with "Relative":** some changes to Shadows and Highlights did not reach the other photos.

### Updating
- Sigma photos you have already edited stay as they are. Where Shadows or Highlights are set, graineo offers to switch to the new processing.
- Stored previews of the corrected cameras are renewed once in the background.

## 1.12.3 · Recover Highlights in Sigma Photos, the Right Picture Right Away

Blown highlights in Sigma photos keep their color and can be brought back with a new slider, the grid and the single photo always show the right picture, and metadata is handled more carefully.

### Improved
- **Sigma: blown highlights keep their color,** on Merrill and Quattro cameras and, below ISO 400, on the SD9, SD14, SD15, DP1, DP1s, DP2 and DP2x. When you darken a photo, clouds, lamps, windows and bright petals stay natural instead of turning into gray or purple patches. This is on automatically and already shows in the fast preview. Where little of the color was recorded, a spot stays pale or its hue can be off.
- **New “Recover Highlights” slider** for Merrill, SD1 and Quattro. It brings back detail in bright areas without darkening the rest of the picture. graineo measures a starting value for each photo; photos you have already edited stay as they are. At 100, everything the sensor still measured comes back; areas that are completely blown stay white. The slider also works with film simulation. Hold ⌥ while dragging to see what can still come back (orange), what already has (blue) and where nothing is left to recover (white). If a photo has no areas that are too bright, it is grayed out.
- **Dragging sliders: ⇧ makes it ten times finer.** ⌥ shows in the photo where sliders such as Exposure, Highlights or Sharpening act and no longer slows them down. You can hold both.
- **Copy metadata field by field:** each group in the dialog unfolds to its fields and values, so you can copy just the city, one keyword or the color label. Right-click a field in the Info panel to copy it on its own.
- **Filter by place as a tree:** the Place column unfolds from country to region, city and district. Country, region and city are also columns of their own. Location fields you filled in count as well as GPS, and "FRANCE", "France" and "FRA" are one country.
- **Moving on to the next photo keeps zoom and position,** so you can compare the same spot across a series.
- **Grayed-out sliders tell you why** when you point at them.
- **Faster:** Sigma photos follow the sliders much more smoothly as you drag, and film simulations are ready sooner.
- **Windows:** graineo runs more smoothly and reliably.

### Fixed
- **Opening a photo shows it right away,** without a black view or a glimpse of another photo.
- **Photos overwritten by another app** get a new preview within seconds (local drives on macOS).
- **Apple Photos:** grid, single photo, export and print now all use the same edited version.
- **"Re-export changed photos" with numbered file names** no longer overwrites the file of a different photo.
- **Metadata:** exports on macOS lost the color label and country when a creator was set. Emptied fields now stay empty, and ratings, labels and keywords are read from PNG files.
- **Fitted photos look like the export:** grain and noise no longer appear coarser than they are.
- **Film simulation:** After changing push, colour couplers or scan levels, colour and brightness are now always right, whatever order you set them in.
- **Merrill in black & white:** the picture has the right brightness straight away and no longer turns darker after a few seconds.
- **Sky selection follows branches and twigs,** without a wide unselected border around trees.
- **AI Denoise no longer starts over** when you switch photos, and its result is kept for the view, export, print and copy.
- **Smart collection counts stay current** after every change.
- **Adding a folder** now always reports the result and shows the new photos right away.
- **HDR:** viewing a single frame of a series always shows that frame, as bright as the photo on its own, and ⌘Z no longer crashes there. “Show sources” selects the right photos.
- **Solo mode:** the window comes to rest after a section was opened, instead of keeping the graphics card busy.

### Updating
- **Unedited Merrill and Quattro photos with very bright areas look slightly different,** because the new slider acts on them automatically. Set it to 0 to turn it off.
- Previews from the Sigma cameras named above are renewed once in the background.

## 1.13.0 · Unreleased

### New
- **Smart collections, condition by condition:** build the rule from rows with a field, a comparison and a value. Every row shows how many photos it finds, and the newest matches appear right in the window. Ask for all conditions or any of them, or combine both with groups.
- **"In the last 30 days":** smart collections and the search can ask for recent photos (`date:<30d`).

### Improved
- The rule of the open smart collection is shown above the photos, with a button to edit it.
- Imported smart collections that you change in graineo keep your rule at the next catalog import.
- **Rating in a smart collection or with a filter set:** a photo that no longer matches stays until you move on, so the next key still applies to the same photo.
