/// <reference types="vite/client" />

interface ImportMetaEnv {
  readonly VITE_BACKEND?: 'mock' | 'tauri';
}

interface ImportMeta {
  readonly env: ImportMetaEnv;
}
