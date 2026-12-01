import { PGliteProvider } from "@electric-sql/pglite-react";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App.tsx";
import { dbReady, migrate } from "./db.ts";
import "./index.css";

const root = createRoot(document.getElementById("root")!);

dbReady
  .then(async (db) => {
    await migrate(db);
    root.render(
      <StrictMode>
        <PGliteProvider db={db}>
          <App />
        </PGliteProvider>
      </StrictMode>,
    );
  })
  .catch((error: unknown) => {
    root.render(<p role="alert">The database could not open: {String(error)}</p>);
  });
