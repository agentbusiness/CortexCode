# {{title}} emails

Email templates for {{title}}, written as React components with React Email. Each email is one file;
the preview server shows every email as it will look, and the export turns them into plain HTML that
any sending service accepts. An app can also render them itself with `render()` from `@react-email/components`.

## Where things go

- `emails/`: one `.tsx` file per email, default-exporting its component; `Email.PreviewProps` holds sample values for the preview.
- `emails/components/`: parts shared by several emails (header with the logo, footer with the address and unsubscribe link).
- `emails/theme.ts`: the colours, fonts and spacing every email uses.
- `emails/static/`: pictures for the preview; in sent emails pictures use full `https://` addresses.

## Commands

- `npm run dev`: the preview at http://localhost:3000, with every email, desktop and mobile widths, and its HTML.
- `npm run export`: the HTML of every email in `out/`.

## Rules

1. Build only from React Email's parts (`Html`, `Head`, `Preview`, `Body`, `Container`, `Section`, `Row`, `Column`, `Text`, `Heading`, `Button`, `Link`, `Img`, `Hr`); they render to tables that mail programs understand.
2. Styles are inline `style` objects or the `<Tailwind>` wrapper; no CSS files, no scripts, no web fonts that need loading.
3. Every email has a `<Preview>` line, a plain-text-friendly layout under 600px wide, and `alt` on every picture.
4. Check a change by running `npm run export`, then looking at the email at both widths in the preview.
