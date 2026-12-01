# First plan: emails

The tasks every new set of emails starts with. The person's request decides what goes into each.

1. Theme: the chosen style's colours, fonts and spacing in `emails/theme.ts`.
2. Frame: a shared header with the logo and a footer with the sender's address and unsubscribe link in `emails/components/`.
3. Emails: one file in `emails/` per email the request names, with `PreviewProps` holding realistic sample values; the sample emails go.
4. Words: subject-worthy `<Preview>` lines and short, clear text with one main button per email.
5. Check: `npm run export` passes, and each email reads well at desktop and mobile width in the preview.
