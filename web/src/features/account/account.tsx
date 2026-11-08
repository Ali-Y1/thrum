// The signed-in user's menu, and creating an org (admins).

import { Building, CircleUser, Contrast, Copy, ShieldCheck } from 'lucide-react';
import { useState } from 'react';
import { useNavigate } from 'react-router-dom';
import { displayName, type Space, type OrgCreated } from '../../api/models';
import type { Session, ThemeMode } from '../../shared/session';
import { DialogShell, Field, PickDialog } from '../../shared/ui/dialogs';
import { Menu, type MenuEntry } from '../../shared/ui/menu';
import { useDialog, useSession, useShowError, useToast } from '../../shared/providers';

export const themeLabel = (mode: ThemeMode): string =>
  mode === 'light' ? 'Light' : mode === 'dark' ? 'Dark' : 'System';

/**
 * Who they are, the space they look at (staff switch it here; a reporter sees
 * theirs), the theme, their account's security, switch org, new org and sign out.
 */
export function AccountMenu() {
  const session = useSession();
  const navigate = useNavigate();
  const pickSpace = usePickSpace();
  const pickTheme = usePickTheme();
  const createOrg = useCreateOrg();
  const user = session.user;
  const org = session.org;
  const space = session.space;
  const entries: MenuEntry[] = [];
  if (user) entries.push({ label: displayName(user), detail: user.email });
  if (org && session.isStaff) {
    entries.push({
      icon: Building,
      label: 'Space',
      detail: space?.name ?? 'Every space',
      onSelect: () => void pickSpace(),
      testId: 'account.space',
    });
  }
  if (org && !session.isStaff && space) {
    entries.push({ icon: Building, label: 'Space', detail: space.name, testId: 'account.space.own' });
  }
  entries.push({
    icon: Contrast,
    label: 'Theme',
    detail: themeLabel(session.themeMode),
    onSelect: () => void pickTheme(),
    testId: 'account.theme',
  });
  entries.push({
    icon: ShieldCheck,
    label: 'Account security',
    onSelect: () => navigate('/security'),
    testId: 'account.security',
  });
  entries.push({ divider: true });
  if (org && session.orgs.length > 1) {
    entries.push({
      label: 'Switch organization',
      onSelect: () => {
        session.leaveOrg();
        navigate('/');
      },
    });
  }
  if (user?.isAdmin) {
    entries.push({ label: 'New organization', onSelect: () => void createOrg(), testId: 'account.neworg' });
  }
  entries.push({
    label: 'Sign out',
    onSelect: () => {
      void session.signOut();
      navigate('/');
    },
    testId: 'account.signout',
  });
  return <Menu icon={CircleUser} label="Account" entries={entries} testId="account.menu" />;
}

/** Staff choose the space they look at in the org: the board, the list and the insights follow it. */
export function usePickSpace() {
  const session = useSession();
  const dialog = useDialog();
  const showError = useShowError();
  return async () => {
    const org = session.org;
    if (!org) return;
    let spaces: Space[];
    try {
      spaces = await session.request((api) => api.listSpaces(org.key));
    } catch (e) {
      await showError(e);
      return;
    }
    const current = session.space?.id ?? null;
    const picked = await dialog<{ value: Space | null }>((close) => (
      <PickDialog
        title="Space"
        close={close}
        options={[null, ...spaces].map((c) => ({
          value: c,
          label: c?.name ?? 'Every space',
          checked: (c?.id ?? null) === current,
          testId: `space.${c?.id ?? 'all'}`,
        }))}
      />
    ));
    if (picked) session.selectSpace(picked.value);
  };
}

/** System, light or dark; remembered on this device. */
export function usePickTheme() {
  const session = useSession();
  const dialog = useDialog();
  return async () => {
    const current = session.themeMode;
    const modes: ThemeMode[] = ['system', 'light', 'dark'];
    const picked = await dialog<{ value: ThemeMode }>((close) => (
      <PickDialog
        title="Theme"
        close={close}
        options={modes.map((m) => ({ value: m, label: themeLabel(m), checked: m === current, testId: `theme.${m}` }))}
      />
    ));
    if (picked) session.setThemeMode(picked.value);
  };
}

/** An admin creates an org, then sees its secrets once. */
export function useCreateOrg() {
  const session = useSession();
  const dialog = useDialog();
  const showError = useShowError();
  return async () => {
    const created = await dialog<OrgCreated>((close) => <NewOrgDialog session={session} close={close} />);
    if (!created) return;
    try {
      await session.reloadOrgs();
    } catch (e) {
      await showError(e);
    }
    await dialog<void>((close) => <SecretsDialog created={created} close={close} />, { dismissible: false });
  };
}

function NewOrgDialog({ session, close }: { session: Session; close: (value?: OrgCreated) => void }) {
  const showError = useShowError();
  const [key, setKey] = useState('');
  const [name, setName] = useState('');
  const [cap, setCap] = useState('0');
  const [errors, setErrors] = useState<{ key?: string | null; name?: string | null; cap?: string | null }>({});
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    const k = key.trim().toUpperCase();
    const n = name.trim();
    const dollars = cap.trim() === '' ? Number.NaN : Number(cap.trim());
    const found = {
      key: /^[A-Z][A-Z0-9]{1,9}$/.test(k) ? null : '2 to 10 capitals or digits, starting with a capital',
      name: n ? null : 'An organization needs a name',
      cap: Number.isFinite(dollars) && dollars >= 0 ? null : 'Dollars per month, 0 for no cap',
    };
    setErrors(found);
    if (found.key || found.name || found.cap) return;
    setBusy(true);
    try {
      // Whole micro-dollars; the field is the only place a float appears.
      const created = await session.request((api) => api.createOrg(k, n, Math.round(dollars * 1_000_000)));
      close(created);
    } catch (e) {
      await showError(e);
    } finally {
      setBusy(false);
    }
  };
  return (
    <DialogShell
      title="New organization"
      onSubmit={() => void submit()}
      actions={
        <>
          <button type="button" className="btn text" disabled={busy} onClick={() => close()}>
            Cancel
          </button>
          <button type="submit" className="btn filled" disabled={busy} data-testid="org.submit">
            Create
          </button>
        </>
      }
    >
      <Field label="Key" value={key} onChange={setKey} hint="SB — items are SB-1, SB-2, …" error={errors.key} autoFocus testId="org.key" />
      <Field label="Name" value={name} onChange={setName} error={errors.name} testId="org.name" />
      <Field
        label="Monthly agent budget (USD)"
        value={cap}
        onChange={setCap}
        helper="Stations stop once it is spent; 0 means no cap"
        error={errors.cap}
        testId="org.cap"
      />
    </DialogShell>
  );
}

/** A secret shown this once, with a copy button. */
export function Secret({ label, value, use }: { label: string; value: string; use?: string }) {
  const toast = useToast();
  return (
    <div className="secret">
      <div className="secret-head">
        <strong>{label}</strong>
        <button
          type="button"
          className="btn text"
          onClick={() => {
            void navigator.clipboard?.writeText(value).then(() => toast('Copied'));
          }}
        >
          <Copy size={16} aria-hidden /> Copy
        </button>
      </div>
      <code className="secret-value" data-testid={`secret.${label}`}>
        {value}
      </code>
      {use && <div className="muted small">{use}</div>}
    </div>
  );
}

function SecretsDialog({ created, close }: { created: OrgCreated; close: () => void }) {
  const key = created.org.key;
  return (
    <DialogShell
      title={`Organization ${key} created`}
      width={480}
      onSubmit={close}
      actions={
        <button type="submit" className="btn filled" data-testid="secrets.done">
          Done
        </button>
      }
    >
      <p>Copy these now: they are shown this once.</p>
      <Secret label="Webhook secret" value={created.webhookSecret} use={`GitHub webhook to /api/v1/forge/github/${key}`} />
      <Secret
        label="Handoff secret"
        value={created.handoffSecret}
        use={`Products sign reports to /api/v1/handoff/${key}/reports`}
      />
    </DialogShell>
  );
}
