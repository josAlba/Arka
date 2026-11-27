/**
 * The closed icon library of servers and groups (SDD §6.10.1): the same keys as the domain
 * (`ICON_KEYS`, Rust), mapped to `lucide-react`. Names live in i18n
 * (`appearance.iconNames.<key>`); the picker groups them by category.
 */
import {
  Archive,
  Blocks,
  BookOpen,
  Bot,
  Briefcase,
  Bug,
  Building2,
  Camera,
  Car,
  ChartColumn,
  Cloud,
  Code,
  Coffee,
  Container,
  Cpu,
  CreditCard,
  Database,
  Factory,
  FileText,
  Film,
  FlaskConical,
  Folder,
  Gift,
  GitBranch,
  Globe,
  GraduationCap,
  HardDrive,
  Heart,
  Hospital,
  House,
  Image,
  Landmark,
  Layers,
  Leaf,
  Mail,
  MapPin,
  MessageSquare,
  Music,
  Network,
  Newspaper,
  Package,
  Plane,
  Rocket,
  Router,
  Scale,
  Server,
  Shield,
  ShoppingCart,
  Star,
  Store,
  Terminal,
  Ticket,
  Truck,
  User,
  Users,
  Utensils,
  Wallet,
  Warehouse,
  Webhook,
  Zap,
  type LucideIcon,
} from 'lucide-react';

export type IconCategory = 'infra' | 'business' | 'content' | 'places' | 'symbols';

export interface LibraryIcon {
  key: string;
  Icon: LucideIcon;
  category: IconCategory;
  /** Extra search terms (Spanish and English) besides the i18n name. */
  terms: string;
}

const icon = (key: string, Icon: LucideIcon, category: IconCategory, terms = ''): LibraryIcon => ({ key, Icon, category, terms });

export const ICON_LIBRARY: readonly LibraryIcon[] = [
  icon('server', Server, 'infra', 'servidor host vps maquina'),
  icon('database', Database, 'infra', 'bd sql mysql postgres datos'),
  icon('cloud', Cloud, 'infra', 'nube aws azure gcp'),
  icon('hard-drive', HardDrive, 'infra', 'disco nas almacenamiento storage'),
  icon('container', Container, 'infra', 'docker kubernetes k8s'),
  icon('cpu', Cpu, 'infra', 'procesador chip hardware'),
  icon('network', Network, 'infra', 'red lan cluster'),
  icon('router', Router, 'infra', 'router wifi gateway'),
  icon('terminal', Terminal, 'infra', 'consola shell ssh'),
  icon('code', Code, 'infra', 'codigo desarrollo dev api'),
  icon('git-branch', GitBranch, 'infra', 'git repositorio ci'),
  icon('globe', Globe, 'infra', 'web internet dominio sitio'),
  icon('webhook', Webhook, 'infra', 'integracion api eventos'),
  icon('blocks', Blocks, 'infra', 'modulos microservicios'),
  icon('layers', Layers, 'infra', 'capas stack entorno'),
  icon('shield', Shield, 'infra', 'seguridad firewall vpn'),
  icon('store', Store, 'business', 'tienda comercio shop ecommerce'),
  icon('shopping-cart', ShoppingCart, 'business', 'carrito compra ecommerce'),
  icon('building', Building2, 'business', 'edificio oficina empresa cliente'),
  icon('landmark', Landmark, 'business', 'banco finanzas gobierno'),
  icon('briefcase', Briefcase, 'business', 'maletin trabajo cliente'),
  icon('factory', Factory, 'business', 'fabrica industria produccion'),
  icon('warehouse', Warehouse, 'business', 'almacen inventario'),
  icon('truck', Truck, 'business', 'camion envios logistica'),
  icon('wallet', Wallet, 'business', 'cartera dinero contabilidad'),
  icon('credit-card', CreditCard, 'business', 'tarjeta pagos facturacion'),
  icon('chart', ChartColumn, 'business', 'grafica analitica metricas estadisticas'),
  icon('scale', Scale, 'business', 'legal balanza juridico'),
  icon('ticket', Ticket, 'business', 'entradas eventos soporte'),
  icon('gift', Gift, 'business', 'regalo promociones'),
  icon('mail', Mail, 'content', 'correo email smtp'),
  icon('message-square', MessageSquare, 'content', 'mensajes chat comentarios'),
  icon('file-text', FileText, 'content', 'documento texto pdf'),
  icon('folder', Folder, 'content', 'carpeta ficheros archivos'),
  icon('archive', Archive, 'content', 'archivo historico backup'),
  icon('package', Package, 'content', 'paquete caja producto'),
  icon('book', BookOpen, 'content', 'libro wiki documentacion blog'),
  icon('newspaper', Newspaper, 'content', 'noticias prensa blog'),
  icon('image', Image, 'content', 'imagen foto galeria'),
  icon('film', Film, 'content', 'video pelicula streaming'),
  icon('music', Music, 'content', 'musica audio radio'),
  icon('camera', Camera, 'content', 'camara foto'),
  icon('users', Users, 'places', 'equipo usuarios personas clientes'),
  icon('user', User, 'places', 'persona usuario perfil'),
  icon('house', House, 'places', 'casa hogar home'),
  icon('hospital', Hospital, 'places', 'hospital clinica salud'),
  icon('graduation-cap', GraduationCap, 'places', 'educacion escuela universidad'),
  icon('utensils', Utensils, 'places', 'restaurante comida'),
  icon('coffee', Coffee, 'places', 'cafeteria cafe bar'),
  icon('map-pin', MapPin, 'places', 'ubicacion mapa sede'),
  icon('plane', Plane, 'places', 'avion viajes turismo'),
  icon('car', Car, 'places', 'coche taller vehiculo'),
  icon('rocket', Rocket, 'symbols', 'cohete lanzamiento startup'),
  icon('flask', FlaskConical, 'symbols', 'laboratorio ciencia pruebas staging'),
  icon('bot', Bot, 'symbols', 'robot ia automatizacion'),
  icon('bug', Bug, 'symbols', 'bicho pruebas qa debug'),
  icon('zap', Zap, 'symbols', 'rayo energia rapido'),
  icon('heart', Heart, 'symbols', 'corazon favorito salud'),
  icon('star', Star, 'symbols', 'estrella destacado premium'),
  icon('leaf', Leaf, 'symbols', 'hoja ecologia verde'),
];

export const ICON_CATEGORIES: readonly IconCategory[] = ['infra', 'business', 'content', 'places', 'symbols'];

const BY_KEY = new Map(ICON_LIBRARY.map((i) => [i.key, i]));

/** The component of a library key (`undefined` for an unknown key). */
export function libraryIcon(key: string): LucideIcon | undefined {
  return BY_KEY.get(key)?.Icon;
}

/** Lower-case text without accents, for searching. */
export function fold(text: string): string {
  return text
    .normalize('NFD')
    .replace(/\p{Diacritic}/gu, '')
    .toLowerCase()
    .trim();
}

/** The icons whose key, name or terms contain every word of `query`. */
export function searchIcons(query: string, nameOf: (key: string) => string): LibraryIcon[] {
  const words = fold(query).split(/\s+/).filter(Boolean);
  if (words.length === 0) return [...ICON_LIBRARY];
  return ICON_LIBRARY.filter((i) => {
    const haystack = fold(`${i.key} ${nameOf(i.key)} ${i.terms}`);
    return words.every((w) => haystack.includes(w));
  });
}
