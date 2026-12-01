export type Product = {
  id: string;
  slug: string;
  name: string;
  description: string;
  /** Price in whole cents of the shop's currency. */
  priceCents: number;
  /** Path under public/, such as /products/mug.jpg. */
  image: string;
};

export const currency = "{{currency}}";

export const products: Product[] = [];

export function getProduct(id: string): Product | undefined {
  return products.find((product) => product.id === id);
}

export function getProductBySlug(slug: string): Product | undefined {
  return products.find((product) => product.slug === slug);
}

export function formatPrice(cents: number): string {
  return new Intl.NumberFormat(undefined, { style: "currency", currency: currency.toUpperCase() }).format(cents / 100);
}
