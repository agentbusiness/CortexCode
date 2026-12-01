# {{title}}

A slide deck written as one HTML page, with no build step and no framework. Each slide is a
`<section class="slide">`; a small script moves between them with the keyboard or a click, and
printing the page saves one slide per PDF page.

## Where things go

- `index.html`: the slides, in order; one `<section class="slide">` each (`slide--title` for a title slide).
- `slides.css`: the design tokens at the top (`--bg`, `--fg`, `--accent`, fonts, sizes) and the slide layout.
- `slides.js`: navigation only; it needs no change to add slides.
- `images/`: pictures used on slides, each with an `alt` text.

## Commands

- `python3 -m http.server 8080`: the deck at http://localhost:8080; reload the page after a save.
- Present: open the page, press F for full screen.
- PDF: print the page and choose "Save as PDF" (landscape, no margins).

## Rules

1. One idea per slide: a heading and at most five short lines, or one picture.
2. Colours, fonts and sizes come from the tokens in `slides.css`; no inline styles.
3. Everything stays in these files and works offline; fonts and pictures are local files.
4. Check a change by reloading the deck, stepping through every slide, and looking at the print preview.
