# First plan: an online shop

The tasks every new shop starts with. The person's request decides what goes into each.

1. Catalogue: the request's products in `src/lib/products.ts`, with pictures in `public/products/`.
2. Frame: the chosen style in `src/app/globals.css`, the header with the shop's name and the cart count, `CartProvider` in `src/app/layout.tsx`.
3. Pages: the product list, one product page with "Add to cart", and the cart page with quantities and the total.
4. Checkout: `src/app/api/checkout/route.ts` creating a Stripe Checkout Session in test mode, and the success page that empties the cart.
5. Check: `npm run build` passes, and a test purchase with card 4242 4242 4242 4242 reaches the success page.
