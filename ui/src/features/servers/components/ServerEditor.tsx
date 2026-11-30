/**
 * Register or edit a server: identity, then its accesses (one per protocol),
 * each with "Probar acceso". Validation is pure (`model/validation`) and shown
 * after the first save attempt or once a field is touched.
 *
 * The real backend tests only what is saved (`capabilities.testUnsavedAccess`):
 * with unsaved changes the button is "Guardar y probar", which registers (or
 * updates) the server, keeps the dialog open and then tests the access.
 */
import { ServerLimitFields } from '@/features/settings/components/bandwidth/LimitButton';
import { SpaceWatchFields } from '@/features/alerts/space/SpaceWatchFields';
import { AnimatePresence } from 'motion/react';
import { ChevronDown, Plus, ServerCog, ShieldAlert } from 'lucide-react';
import { useId, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Dialog, Field, TextInput } from '@/design-system/primitives';
import type { AccessKind, LocalFolderDto, ServerDto, ServerGroupDto, ServerInputDto } from '@/lib/contracts';
import { errorText } from '@/lib/errors';
import { ACCENT_HUE, hueOf } from '@/design-system/identity';
import { IdentityAvatar } from '@/design-system/IdentityAvatar';
import { useIdentityTones } from '@/design-system/useIdentityTones';
import { useCapabilities, useRegisterServer, useServerGroups, useServers, useSetServerAppearance, useUpdateServer } from '@/lib/ipc';
import { defaultIcon, resolveIcon } from '@/shell/identity';
import { draftToAppearance, sameDraft, serverDraft, type AppearanceDraft } from '../model/appearance';
import { AppearanceEditor } from './appearance/AppearanceEditor';
import { GroupPicker } from './groups/GroupPicker';
import { useToasts } from '@/shell/toasts';
import { useTasksUi } from '@/features/tasks/store';
import {
  addableKinds,
  emptyAccess,
  emptyServerForm,
  formFromServer,
  hostIsOptional,
  isDatabase,
  lenderOf,
  loginLender,
  sftpLoginOf,
  usesSftpLogin,
  toServerInput,
  type AccessForm,
  type FormAccessKind,
  type ServerForm,
} from '../model/form';
import { hasErrors, validateServerForm } from '../model/validation';
import { AccessFields } from './AccessFields';
import { ACCESS_ICON } from './accessIcons';

export interface ServerEditorProps {
  open: boolean;
  onClose: () => void;
  /** Edit this server; create when undefined. */
  server?: ServerDto;
  onCreated?: (serverId: string) => void;
  /** Open with the appearance section expanded. */
  showAppearance?: boolean;
}

export function ServerEditor({ open, onClose, server, onCreated, showAppearance = false }: ServerEditorProps) {
  const { t } = useTranslation();
  const caps = useCapabilities();
  // Set once the server exists (edit, or created by "Guardar y probar").
  const [savedId, setSavedId] = useState<string | undefined>(server?.id);
  // Changes not saved yet (the real backend tests the saved configuration).
  const [dirty, setDirty] = useState(false);
  const mode = savedId ? 'edit' : 'create';
  const servers = useServers();
  const groups = useServerGroups();
  const groupLabel = useId();
  const register = useRegisterServer();
  const update = useUpdateServer();
  const setAppearance = useSetServerAppearance();
  const toast = useToasts((s) => s.push);
  const openCreateFromFolder = useTasksUi((s) => s.openCreateFromFolder);
  const [savedDraft, setSavedDraft] = useState<AppearanceDraft>(() => serverDraft(server));
  const [appearance, setAppearanceDraft] = useState<AppearanceDraft>(savedDraft);
  const [appearanceOpen, setAppearanceOpen] = useState(showAppearance);
  const [form, setFormState] = useState<ServerForm>(() => (server ? formFromServer(server) : emptyServerForm()));
  const setForm = (update: (f: ServerForm) => ServerForm) => {
    setFormState(update);
    setDirty(true);
  };
  const [submitted, setSubmitted] = useState(false);
  const [touched, setTouched] = useState<{ name?: boolean; host?: boolean }>({});

  const errors = useMemo(
    () => validateServerForm(form, servers.data ?? [], mode, savedId),
    [form, servers.data, mode, savedId],
  );
  const pending = register.isPending || update.isPending || setAppearance.isPending;
  const untrusted = form.accesses.some((a) => a.kind === 'sftp' && !a.hostKey);

  const patchAccess = (kind: FormAccessKind, patch: Partial<AccessForm>) =>
    setForm((f) => ({ ...f, accesses: f.accesses.map((a) => (a.kind === kind ? { ...a, ...patch } : a)) }));
  // With an SFTP (or FTP) login to borrow, a new database, FTP or Redis access uses it by
  // default (SDD §6.2): «Usar el usuario y la contraseña de SFTP».
  const addAccess = (kind: FormAccessKind) =>
    setForm((f) => {
      const lender = loginLender(f, kind);
      const loginFrom = lender?.kind === 'sftp' || lender?.kind === 'ftp' ? lender.kind : null;
      return { ...f, accesses: [...f.accesses, { ...emptyAccess(kind), ...(kind === 'local' ? {} : { user: '' }), loginFrom }] };
    });
  const removeAccess = (kind: FormAccessKind) => setForm((f) => ({ ...f, accesses: f.accesses.filter((a) => a.kind !== kind) }));

  /** Registers or updates the server. Resolves with its id, or `null` (invalid form or failure). */
  const persist = async (): Promise<string | null> => {
    setSubmitted(true);
    if (hasErrors(errors)) return null;
    const input = toServerInput(form);
    try {
      let id = savedId;
      if (id) {
        await update.mutateAsync({ serverId: id, input });
        toast({ tone: 'ok', text: t('servers.editor.saved', { name: input.name }) });
      } else {
        id = await register.mutateAsync(input);
        setSavedId(id);
        const created = id;
        const folder = createTaskFolder(input);
        toast({
          tone: 'ok',
          text: t('servers.editor.created', { name: input.name }),
          // «Crear tarea de esta carpeta» (SDD §14.4): the wizard at the folder of the Local access.
          ...(folder
            ? { action: { label: t('servers.editor.createTaskFromFolder'), run: () => openCreateFromFolder(created, folder) }, ttlMs: 10_000 }
            : {}),
        });
        onCreated?.(id);
      }
      if (!sameDraft(appearance, savedDraft)) {
        await setAppearance.mutateAsync({ serverId: id, appearance: draftToAppearance(appearance) });
        setSavedDraft(appearance);
      }
      setDirty(false);
      return id;
    } catch (e) {
      toast({ tone: 'err', text: t('toast.commandFailed', { message: errorText(t, e) }) });
      return null;
    }
  };

  const save = () => {
    // Created by "Guardar y probar" and untouched since: nothing left to save.
    if (savedId && !server && !dirty) {
      onClose();
      return;
    }
    void persist().then((id) => id && onClose());
  };

  const trusted = (kind: FormAccessKind, patch: Partial<AccessForm>) =>
    setFormState((f) => {
      // A database tunnel with the SFTP login trusted the key of the SFTP access (SDD §6.2).
      const borrowed = f.accesses.some((a) => a.kind === kind && isDatabase(a.kind) && usesSftpLogin(a.tunnel));
      const key = patch.tunnel?.hostKey;
      return {
        ...f,
        accesses: f.accesses.map((a) =>
          a.kind === kind ? { ...a, ...patch } : borrowed && key && a.kind === 'sftp' ? { ...a, hostKey: key } : a,
        ),
      };
    });
  const saveBeforeTest = !caps.testUnsavedAccess && (!savedId || dirty) ? persist : undefined;

  const showName = submitted || touched.name;
  const showHost = submitted || touched.host;
  const hostOptional = hostIsOptional(form);
  const addable = addableKinds(form);

  return (
    <Dialog
      open={open}
      onOpenChange={(o) => !o && onClose()}
      size="lg"
      modalLock
      icon={<ServerCog size={18} />}
      title={server ? t('servers.editor.editTitle', { name: server.name }) : t('servers.editor.createTitle')}
      description={t('servers.editor.description')}
      footer={
        <>
          {untrusted && form.host.trim() && (
            <p className="mr-auto flex max-w-[420px] items-start gap-2 text-xs leading-relaxed text-warn">
              <ShieldAlert size={14} className="mt-px shrink-0" aria-hidden />
              {t('servers.editor.untrustedWarning', { host: form.host.trim() })}
            </p>
          )}
          <Button variant="ghost" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button variant="primary" disabled={pending} onClick={save}>
            {savedId ? t('servers.editor.save') : t('servers.editor.create')}
          </Button>
        </>
      }
    >
      <form
        className="flex flex-col gap-5"
        onSubmit={(e) => {
          e.preventDefault();
          save();
        }}
        noValidate
      >
        <div className="grid grid-cols-[1fr_1.4fr] gap-4">
          <Field
            label={t('servers.editor.name')}
            error={showName && errors.name ? t(errors.name === 'taken' ? 'servers.editor.errors.nameTaken' : 'servers.editor.errors.nameRequired') : null}
          >
            {({ id, describedBy, invalid }) => (
              <TextInput
                id={id}
                autoFocus
                spellCheck={false}
                placeholder={t('servers.editor.namePlaceholder')}
                aria-describedby={describedBy}
                aria-invalid={invalid || undefined}
                value={form.name}
                onChange={(e) => setForm((f) => ({ ...f, name: e.target.value }))}
                onBlur={() => setTouched((x) => ({ ...x, name: true }))}
              />
            )}
          </Field>
          <Field
            label={t('servers.editor.host')}
            hint={hostOptional ? t('servers.editor.hostOptionalHint') : t('servers.editor.hostHint')}
            error={showHost && errors.host ? t(errors.host === 'invalid' ? 'servers.editor.errors.hostInvalid' : 'servers.editor.errors.hostRequired') : null}
          >
            {({ id, describedBy, invalid }) => (
              <TextInput
                id={id}
                mono
                spellCheck={false}
                autoCapitalize="off"
                placeholder={hostOptional ? 'localhost' : t('servers.editor.hostPlaceholder')}
                aria-describedby={describedBy}
                aria-invalid={invalid || undefined}
                value={form.host}
                onChange={(e) => setForm((f) => ({ ...f, host: e.target.value }))}
                onBlur={() => setTouched((x) => ({ ...x, host: true }))}
              />
            )}
          </Field>
        </div>

        {(groups.data?.length ?? 0) > 0 && (
          <div className="flex flex-col gap-1.5">
            <div className="flex items-baseline justify-between gap-2">
              <span id={groupLabel} className="text-xs font-medium text-fg-2">
                {t('groups.editor.label')}
              </span>
              <span className="text-xs text-fg-3">{t('groups.editor.hint')}</span>
            </div>
            <GroupPicker
              groups={groups.data ?? []}
              value={form.groupId ?? null}
              onChange={(groupId) => setForm((f) => ({ ...f, groupId }))}
              labelledBy={groupLabel}
            />
          </div>
        )}

        <AppearanceSection
          name={form.name.trim() || t('servers.editor.namePlaceholder')}
          value={appearance}
          onChange={(next) => {
            setAppearanceDraft(next);
            setDirty(true);
          }}
          open={appearanceOpen}
          onToggle={() => setAppearanceOpen((o) => !o)}
          inheritedGroup={groups.data?.find((g) => g.id === form.groupId) ?? null}
          accesses={form.accesses.map((a) => a.kind)}
        />

        <section aria-labelledby="server-accesses" className="flex flex-col gap-3">
          <div className="flex items-baseline justify-between">
            <h3 id="server-accesses" className="text-sm font-semibold text-fg-1">
              {t('servers.editor.accesses')}
            </h3>
            <span className="text-xs text-fg-3">{t('servers.editor.accessesHint')}</span>
          </div>
          <AnimatePresence initial={false} mode="popLayout">
            {form.accesses.map((a) => (
              <AccessFields
                key={a.kind}
                access={a}
                issues={errors.access[a.kind]}
                showErrors={submitted}
                mode={mode}
                {...(savedId ? { serverId: savedId } : {})}
                host={form.host}
                serverName={form.name}
                onChange={(patch) => patchAccess(a.kind, patch)}
                onTrusted={(patch) => trusted(a.kind, patch)}
                onRemove={() => removeAccess(a.kind)}
                {...(saveBeforeTest ? { saveBeforeTest } : {})}
                hasSftp={form.accesses.some((x) => x.kind === 'sftp')}
                {...(sftpLoginOf(form) ? { sftp: sftpLoginOf(form) } : {})}
                lender={a.loginFrom ? lenderOf(form, a) : loginLender(form, a.kind)}
              />
            ))}
          </AnimatePresence>
          {addable.length > 0 && (
            <div className={form.accesses.length === 0 ? 'grid grid-cols-3 gap-3' : 'flex flex-wrap gap-2'}>
              {addable.map((kind) => {
                const Icon = ACCESS_ICON[kind];
                return form.accesses.length === 0 ? (
                  <button
                    key={kind}
                    type="button"
                    onClick={() => addAccess(kind)}
                    className="group flex flex-col items-start gap-2 rounded-md border border-dashed border-border-2 px-4 py-3.5 text-left transition-colors duration-150 hover:border-fg-3 hover:bg-hover"
                  >
                    <span className="flex items-center gap-2 text-sm font-medium text-fg-1">
                      <Icon size={15} className="text-fg-3 group-hover:text-fg-1" aria-hidden />
                      {t(`access.${kind}`)}
                    </span>
                    <span className="text-xs text-fg-3">{t(`servers.editor.kindHint.${kind}`)}</span>
                  </button>
                ) : (
                  <Button key={kind} size="sm" variant="ghost" icon={<Plus size={13} aria-hidden />} onClick={() => addAccess(kind)}>
                    {t(`access.${kind}`)}
                  </Button>
                );
              })}
            </div>
          )}
          {submitted && errors.accesses && <p className="text-xs text-err">{t('servers.editor.errors.accessesRequired')}</p>}
        </section>
        {/* The space watch of the server (SDD §10.9). */}
        {mode === 'edit' && <SpaceWatchFields serverId={savedId ?? null} />}
        {/* The speed limit of the server (SDD §10.17). */}
        {mode === 'edit' && <ServerLimitFields serverId={savedId ?? null} name={server?.name ?? form.name} />}
        <button type="submit" hidden aria-hidden tabIndex={-1} />
      </form>
    </Dialog>
  );
}

/**
 * The folder a new server offers to back up: its `Local` access has one and it is the only way
 * to its files (with SFTP or FTP the task would read the server, not this computer).
 */
function createTaskFolder(input: ServerInputDto): LocalFolderDto | null {
  if (input.accesses.some((a) => a.kind === 'sftp' || a.kind === 'ftp')) return null;
  const local = input.accesses.find((a) => a.kind === 'local');
  return local?.kind === 'local' && local.folder ? local.folder : null;
}

/** "Apariencia": a summary row (avatar, where the colour comes from) that unfolds the editor. */
function AppearanceSection({
  name,
  value,
  onChange,
  open,
  onToggle,
  inheritedGroup,
  accesses,
}: {
  name: string;
  value: AppearanceDraft;
  onChange: (value: AppearanceDraft) => void;
  open: boolean;
  onToggle: () => void;
  inheritedGroup: ServerGroupDto | null;
  accesses: readonly AccessKind[];
}) {
  const { t } = useTranslation();
  const inherited = inheritedGroup?.identity.color
    ? { hue: inheritedGroup.identity.hue, label: t('appearance.inherit.group', { name: inheritedGroup.name }) }
    : { hue: ACCENT_HUE, label: t('appearance.inherit.accent') };
  const tones = useIdentityTones(value.color ? hueOf(value.color) : inherited.hue);
  const { Icon, src } = resolveIcon(value.icon ?? undefined, defaultIcon('server', accesses));
  const source = value.color
    ? t('appearance.source.own')
    : inheritedGroup?.identity.color
      ? t('appearance.source.group', { name: inheritedGroup.name })
      : t('appearance.source.accent');
  return (
    <section aria-labelledby="server-appearance" className="flex flex-col gap-4 rounded-lg border border-border-1 p-3.5">
      <div className="flex items-center gap-3">
        <IdentityAvatar tones={tones} icon={Icon} imageSrc={src} size={36} />
        <div className="min-w-0 flex-1">
          <h3 id="server-appearance" className="text-sm font-semibold text-fg-1">
            {t('appearance.title')}
          </h3>
          <p className="truncate text-xs text-fg-3">
            {name} · {source}
          </p>
        </div>
        <Button
          size="sm"
          variant="ghost"
          aria-expanded={open}
          aria-controls="server-appearance-editor"
          icon={<ChevronDown size={13} aria-hidden style={{ transform: open ? 'rotate(180deg)' : undefined, transition: 'transform 160ms' }} />}
          onClick={onToggle}
        >
          {open ? t('appearance.hide') : t('appearance.customize')}
        </Button>
      </div>
      {open && (
        <div id="server-appearance-editor">
          <AppearanceEditor value={value} onChange={onChange} kind="server" inherited={inherited} accesses={accesses} />
        </div>
      )}
    </section>
  );
}
