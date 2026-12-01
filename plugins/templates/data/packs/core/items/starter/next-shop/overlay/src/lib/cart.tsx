"use client";

import { createContext, useContext, useEffect, useMemo, useState, type ReactNode } from "react";

export type CartLine = { productId: string; quantity: number };

type Cart = {
  lines: CartLine[];
  count: number;
  add: (productId: string, quantity?: number) => void;
  setQuantity: (productId: string, quantity: number) => void;
  remove: (productId: string) => void;
  clear: () => void;
};

const STORAGE_KEY = "cart";
const CartContext = createContext<Cart | null>(null);

export function CartProvider({ children }: { children: ReactNode }) {
  const [lines, setLines] = useState<CartLine[]>([]);
  const [loaded, setLoaded] = useState(false);

  useEffect(() => {
    try {
      const saved = localStorage.getItem(STORAGE_KEY);
      if (saved) setLines(JSON.parse(saved) as CartLine[]);
    } catch {
      // A broken or blocked storage starts an empty cart.
    }
    setLoaded(true);
  }, []);

  useEffect(() => {
    if (!loaded) return;
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(lines));
    } catch {
      // The cart still works for this visit.
    }
  }, [lines, loaded]);

  const cart = useMemo<Cart>(() => {
    const setQuantity = (productId: string, quantity: number) =>
      setLines((current) =>
        quantity <= 0
          ? current.filter((line) => line.productId !== productId)
          : current.map((line) => (line.productId === productId ? { productId, quantity } : line)),
      );
    return {
      lines,
      count: lines.reduce((sum, line) => sum + line.quantity, 0),
      add: (productId, quantity = 1) =>
        setLines((current) => {
          const found = current.find((line) => line.productId === productId);
          if (!found) return [...current, { productId, quantity }];
          return current.map((line) =>
            line.productId === productId ? { productId, quantity: line.quantity + quantity } : line,
          );
        }),
      setQuantity,
      remove: (productId) => setQuantity(productId, 0),
      clear: () => setLines([]),
    };
  }, [lines]);

  return <CartContext.Provider value={cart}>{children}</CartContext.Provider>;
}

export function useCart(): Cart {
  const cart = useContext(CartContext);
  if (!cart) throw new Error("useCart() needs <CartProvider> around the app in src/app/layout.tsx");
  return cart;
}
