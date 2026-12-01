import { serve } from "@hono/node-server";
import { serveStatic } from "@hono/node-server/serve-static";
import { zValidator } from "@hono/zod-validator";
import { Hono } from "hono";
import { z } from "zod";
import { db } from "./db";

type Item = { id: number; name: string; status: string; created_at: string };

const itemInput = z.object({
  name: z.string().trim().min(1).max(200),
  status: z.enum(["open", "done"]).optional(),
});

const items = new Hono()
  .get("/", (c) => c.json(db.prepare("select * from item order by id desc").all() as Item[]))
  .post("/", zValidator("json", itemInput), (c) => {
    const { name, status } = c.req.valid("json");
    const row = db
      .prepare("insert into item (name, status) values (?, ?) returning *")
      .get(name, status ?? "open") as Item;
    return c.json(row, 201);
  })
  .patch("/:id", zValidator("json", itemInput.partial()), (c) => {
    const { name, status } = c.req.valid("json");
    const row = db
      .prepare("update item set name = coalesce(?, name), status = coalesce(?, status) where id = ? returning *")
      .get(name ?? null, status ?? null, Number(c.req.param("id"))) as Item | undefined;
    return row ? c.json(row) : c.json({ error: "Item not found" }, 404);
  })
  .delete("/:id", (c) => {
    const result = db.prepare("delete from item where id = ?").run(Number(c.req.param("id")));
    return result.changes ? c.body(null, 204) : c.json({ error: "Item not found" }, 404);
  });

const app = new Hono();
app.route("/api/items", items);
app.onError((error, c) => {
  console.error(error);
  return c.json({ error: error.message }, 500);
});
// In production the same server hands out the built front from dist/.
app.use("/*", serveStatic({ root: "./dist" }));

const port = Number(process.env.PORT ?? 8787);
serve({ fetch: app.fetch, port }, (info) => {
  console.log(`API on http://localhost:${info.port}`);
});
