// Envoltorio del CLI de Tauri: el package.json vive en `ui/` y `src-tauri/` es hermano,
// así que el CLI no lo encuentra buscando hacia abajo. Fijamos las rutas explícitamente.
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const require = createRequire(import.meta.url);
process.env.TAURI_APP_PATH ??= fileURLToPath(new URL('../../src-tauri', import.meta.url));
process.env.TAURI_FRONTEND_PATH ??= fileURLToPath(new URL('..', import.meta.url));

const cli = require('@tauri-apps/cli/main');
cli.run(process.argv.slice(2), 'npm run tauri').catch((err) => {
  cli.logError(err.message);
  process.exit(1);
});
