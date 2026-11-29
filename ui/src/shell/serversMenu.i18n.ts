/** Texts of the «Servidores ▾» top-bar entry and its server picker (SDD §14.2); es is the source. */
import type { DeepString } from '@/i18n/types';

export const serversMenuEs = {
  trigger: 'Servidores',
  current: 'vista actual',
  items: {
    servers: 'Servidores',
    git: 'Git',
    databases: 'Bases de datos',
    containers: 'Contenedores',
    files: 'Explorador de ficheros…',
    terminal: 'Terminal…',
  },
  picker: {
    files: {
      title: 'Explorar ficheros',
      description: 'Elige el servidor cuyos ficheros quieres ver.',
    },
    terminal: {
      title: 'Abrir terminal',
      description: 'Elige el servidor en el que abrir una terminal.',
    },
    list: 'Servidores',
    empty: 'Aún no hay servidores.',
    addServer: 'Añadir servidor',
    loading: 'Comprobando los accesos…',
  },
} as const;

export const serversMenuEn: DeepString<typeof serversMenuEs> = {
  trigger: 'Servers',
  current: 'current view',
  items: {
    servers: 'Servers',
    git: 'Git',
    databases: 'Databases',
    containers: 'Containers',
    files: 'File explorer…',
    terminal: 'Terminal…',
  },
  picker: {
    files: {
      title: 'Browse files',
      description: 'Choose the server whose files you want to see.',
    },
    terminal: {
      title: 'Open terminal',
      description: 'Choose the server to open a terminal on.',
    },
    list: 'Servers',
    empty: 'There are no servers yet.',
    addServer: 'Add server',
    loading: 'Checking the accesses…',
  },
};
