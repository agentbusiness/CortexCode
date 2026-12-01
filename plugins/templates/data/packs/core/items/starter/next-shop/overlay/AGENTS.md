# {{title}}

An online shop built with Next.js (App Router) and TypeScript: product pages, a cart kept in the
browser, and checkout through Stripe Checkout in test mode. Prices are in `{{currency}}`, stored as
whole cents. Styling is Tailwind CSS.

## Where things go

- `src/lib/products.ts`: the catalogue (id, slug, name, description, price in cents, image) and lookups.
- `src/lib/cart.tsx`: the cart (`CartProvider`, `useCart()`), saved in the browser's storage; wrap the app with it in `src/app/layout.tsx`.
- `src/app/page.tsx`: the product list; `src/app/products/[slug]/page.tsx`: one product; `src/app/cart/page.tsx`: the cart.
- `src/app/api/checkout/route.ts`: creates the Stripe Checkout Session; `src/app/checkout/success/page.tsx`: the thank-you page.
- `.env.local`: `STRIPE_SECRET_KEY` (a test key, `sk_test_...`, that the person adds) and `NEXT_PUBLIC_SITE_URL`; `.env.example` lists them.

## Commands

- `npm run dev`: the shop at http://localhost:3000, updated on every save.
- `npm run build`: type check and the production build.
- `npm run start`: the built shop at http://localhost:3000.
- `npm run lint`: ESLint over the project.

## Rules

1. Payments run in Stripe test mode only; no key is ever written in code or committed. Without `STRIPE_SECRET_KEY` the checkout route answers with a clear error.
2. The checkout route takes product ids and quantities only and reads prices from `products.ts`; it never trusts a price sent by the browser.
3. Money is whole cents in code and is shown with `Intl.NumberFormat` in `{{currency}}`.
4. Components using `useCart()` start with `"use client"`; product pages stay server components.
5. Check a change by running `npm run build`, then adding to the cart and paying with Stripe's test card 4242 4242 4242 4242 in the preview.
