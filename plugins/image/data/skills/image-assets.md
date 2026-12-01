Making a project's pictures (hero, illustration, product, icon set) and saving them with alt text.

- Tool `image` makes a picture from your prompt, or changes one (`edit`). Its result names each
  picture as `picture:pic-…` and shows it to you.
- Screens and layouts are drawn with `mockup`, not `image`. Icons and simple shapes in the
  interface are SVG you write, or an icon set the project already has (`cx design icons <words>`).
- A picture is kept only when it is saved into the project. Saving writes the file at the project's
  own place for pictures, its smaller sizes for phones, and gives you the `<img>` to use.

## 1. Decide what the page needs

1. Read the page or component the picture goes into: its section, its text, the space it fills.
2. Pick the size by that space: `wide` for a hero or a banner image, `banner` for a thin band,
   `square` for a card or a product, `tall` for a phone screen or a poster, `icon` for an app icon.
3. Make one picture per place. Several places with one look: make the first, save it, then the
   rest (the saved ones guide the look of the next).

## 2. Write the prompt

1. Start with the person's own words for what the picture shows.
2. Add, in plain words: the subject, where it is, the light, the angle, the kind of picture
   (photograph, flat illustration, 3D render, line drawing).
3. Leave out colours and mood unless the person named them: the project's style is added for you.
4. No words inside the picture unless the person asked for them; the page's text stays HTML.

## 3. Make, look, choose

1. Call `image` with `prompt`, `size` and `count` (2 to 4 when the person should choose).
2. Look at what came back. When one fits, say which and why in one line, and let the person keep
   it in the conversation, or save it yourself (step 4) when they asked you to put it in place.
3. When a part is wrong, change only that part: `image` with `edit` (the picture's key), `prompt`
   saying what should change, and `region` (`{"x":0.6,"y":0.1,"w":0.3,"h":0.3}`, fractions of the
   width and height from the top left).

## 4. Save it into the project

```bash
cx call image.save '{"path":"pic-<id>","project_id":"'$CORTEX_PROJECT_ID'","name_hint":"<two or three words>","alt":"<what it shows, for someone who cannot see it>"}'
```

- The answer lists the files (`public/images/<name>.webp` and its sizes) and an `<img>` with
  `srcset`, `width`, `height` and `alt`. Put that tag in the page with `edit`; in a framework that
  has its own image component, use that component with the same file, width, height and alt.
- Alt text says what the picture shows and why it is there, in one sentence; a purely decorative
  picture gets `alt=""` in the page.

## 5. The icon set

When the person wants the site's icon, favicon or sharing picture from one picture:

```bash
cx call image.icons.run '{"path":"pic-<id>","project_id":"'$CORTEX_PROJECT_ID'"}'
```

The answer lists the files it wrote and the `<head>` lines; add those lines to the layout or
`index.html` with `edit` (a Next.js `app/` project needs none).

## 6. Other changes

- A transparent ground (a product or a person cut out): `cx call image.cutout.run '{"path":"pic-<id>","wait":true}'`.
- A larger copy: `cx call image.upscale.run '{"path":"pic-<id>","wait":true}'`.
- A drawing as SVG (a logo, a simple illustration): `cx call image.vector.run '{"path":"pic-<id>","wait":true}'`.

Each answers a job whose `items[0].picture` is the new picture's key; save that one as in step 4.
