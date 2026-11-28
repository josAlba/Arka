/** The icon of each container action (buttons and confirmation). */
import { Play, RotateCw, Square } from 'lucide-react';
import type { ContainerAction } from '@/lib/contracts-containers';

export const ACTION_ICON: Record<ContainerAction, typeof Play> = { start: Play, stop: Square, restart: RotateCw };
