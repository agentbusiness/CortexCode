# {{title}}

A phone app for iPhone and Android built with Expo and React Native, in TypeScript. Screens are
files under `app/` (Expo Router). The same code also runs in a web browser, which is how the
preview shows it; the person tries the real app on a phone with Expo Go or in a simulator.

## Where things go

- `app/`: one file per screen; its path is the route. `app/_layout.tsx` is the root navigator, `app/(tabs)/` the tab bar and its screens.
- `components/`: shared parts; `hooks/`: shared logic.
- `constants/theme.ts`: the colours and fonts for light and dark; every style reads from it.
- `assets/images/`: the icon, the splash picture and pictures used in screens.
- `app.json`: the app's name, icon, splash screen and bundle identifiers.

## Commands

- `npx expo start`: the dev server; a QR code opens the app in Expo Go on a phone, `i` opens the iOS simulator, `a` the Android emulator.
- `npm run web`: the app in a browser at http://localhost:8081.
- `npm run lint`: ESLint over the project; `npx tsc --noEmit`: the type check.
- `npx expo install <package>`: add a package in the version that fits this Expo SDK.
- Store builds use EAS (`npx eas-cli build`), which needs the person's Expo account.

## Rules

1. React Native parts only (`View`, `Text`, `Pressable`, `ScrollView`, `Image`); no HTML tags.
2. Styles with `StyleSheet.create`, colours and fonts from `constants/theme.ts`.
3. Add packages with `npx expo install`, never a bare `npm install`, so versions match the SDK.
4. Check a change by running `npx tsc --noEmit` and `npm run lint`, then using the screen in the web preview.
