# First plan: a phone app

The tasks every new phone app starts with. The person's request decides what goes into each.

1. Identity: the app's name, icon and splash screen in `app.json` and `assets/images/`.
2. Theme: the chosen style's colours and fonts in `constants/theme.ts`, light and dark.
3. Navigation: the tabs or stack the request names in `app/_layout.tsx` and `app/(tabs)/_layout.tsx`, replacing the sample screens.
4. Screens: one file in `app/` per screen the request names, with its data kept on the phone (`expo-sqlite` or `AsyncStorage`, added with `npx expo install`).
5. Check: `npx tsc --noEmit` and `npm run lint` pass, and each screen works in the web preview.
