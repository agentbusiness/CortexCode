import { toNextJsHandler } from "better-auth/next-js";
import { auth } from "@/lib/auth";

// Sign-in: everything under /api/auth (Better Auth).
export const { GET, POST } = toNextJsHandler(auth);
