// Routes: the handoff exchange, then sign-in, the org
// picker or the org, by session state. Hash routes, so a handoff link works for any
// app on the board: `/#/exchange?code=…&item=AC-12` for someone a product may
// sign in, `/#/items/AC-12` for anyone else.

import { QueryClientProvider, type QueryClient } from '@tanstack/react-query';
import { useEffect, useRef, useState } from 'react';
import {
  HashRouter,
  Navigate,
  Outlet,
  Route,
  Routes,
  useLocation,
  useNavigate,
  useParams,
  useSearchParams,
} from 'react-router-dom';
import { trackInput } from '../shared/lib/idle';
import type { Session } from '../shared/session';
import { Centered, Spinner } from '../shared/ui/common';
import { DialogProvider, ErrorBody, SessionProvider, ToastProvider, useSession } from '../shared/providers';
import { SignInScreen } from '../features/account/sign-in';
import { OrgsScreen } from '../features/account/orgs';
import { OrgShell, StaffOnly } from './org-shell';
import { ItemsView } from '../features/items/items-view';
import { ItemDetailScreen } from '../features/items/item-detail';
import { ContractEditor } from '../features/items/contract-editor';
import { FollowUpScreen, NewItemScreen } from '../features/items/new-item';
import { ArtifactScreen } from '../features/items/artifact';
import { InsightsScreen } from '../features/insights/insights';
import { SettingsScreen } from '../features/settings/settings';
import { StationScreen } from '../features/settings/stations';
import { DecisionsScreen } from '../features/decisions/decisions';
import { ChatScreen } from '../features/chat/chat';
import { SecurityScreen } from '../features/account/security';
import { DeviceScreen } from '../features/account/device';
import { PhoneScreen } from '../features/account/phone';
import { RoutineRunScreen, RoutineScreen, RoutinesScreen } from '../features/routines/routines';
import { FeatureMapScreen } from '../features/feature-map/feature-map';
import { ConnectScreen } from '../features/account/connect';

export function App({ session, queries }: { session: Session; queries: QueryClient }) {
  useEffect(() => trackInput(), []);
  return (
    <SessionProvider session={session}>
      <QueryClientProvider client={queries}>
        <ToastProvider>
          <DialogProvider>
            <ThemeSync />
            <HashRouter>
              <AppRoutes />
            </HashRouter>
          </DialogProvider>
        </ToastProvider>
      </QueryClientProvider>
    </SessionProvider>
  );
}

export function AppRoutes() {
  return (
    <Routes>
      <Route path="/exchange" element={<ExchangeScreen />} />
      <Route element={<SignedIn />}>
        <Route path="/security" element={<SecurityScreen />} />
        <Route path="/device" element={<DeviceScreen />} />
        <Route path="/phone" element={<PhoneScreen />} />
        <Route path="/connect" element={<ConnectScreen />} />
        <Route path="/items/new" element={<WithOrg><NewItemScreen /></WithOrg>} />
        <Route path="/items/:key" element={<ItemDetailScreen />} />
        <Route path="/items/:key/contract" element={<ContractEditor />} />
        <Route path="/items/:key/follow-up" element={<FollowUpScreen />} />
        <Route path="/artifacts/:id" element={<ArtifactScreen />} />
        <Route path="/stations/:station" element={<WithOrg><StaffOnly><StationScreen /></StaffOnly></WithOrg>} />
        <Route element={<WithOrg><OrgShell /></WithOrg>}>
          <Route index element={<ItemsView />} />
          <Route path="/chat/:id?" element={<ChatScreen />} />
          <Route path="/decisions" element={<StaffOnly><DecisionsScreen /></StaffOnly>} />
          <Route path="/routines" element={<StaffOnly><RoutinesScreen /></StaffOnly>} />
          <Route path="/routines/:name" element={<StaffOnly><RoutineScreen /></StaffOnly>} />
          <Route path="/routine-runs/:id" element={<StaffOnly><RoutineRunScreen /></StaffOnly>} />
          {/* Connections, runners and secrets are pages of the settings; old links follow. */}
          <Route path="/connections" element={<Navigate to="/settings/connections" replace />} />
          <Route path="/connections/:name" element={<MovedToSettings section="connections" />} />
          <Route path="/feature-map/:project?" element={<StaffOnly><FeatureMapScreen /></StaffOnly>} />
          <Route path="/insights" element={<StaffOnly><InsightsScreen /></StaffOnly>} />
          <Route path="/runners" element={<Navigate to="/settings/runners" replace />} />
          <Route path="/secrets" element={<Navigate to="/settings/secrets" replace />} />
          <Route path="/settings/:tab?" element={<StaffOnly><SettingsScreen /></StaffOnly>} />
          <Route path="/settings/:tab/:sub" element={<StaffOnly><SettingsScreen /></StaffOnly>} />
        </Route>
        <Route path="*" element={<Navigate to="/" replace />} />
      </Route>
    </Routes>
  );
}

/** The theme the user chose (system, light or dark) applies at once. */
function ThemeSync() {
  const session = useSession();
  const mode = session.themeMode;
  useEffect(() => {
    const root = document.documentElement;
    if (mode === 'system') delete root.dataset.theme;
    else root.dataset.theme = mode;
  }, [mode]);
  return null;
}

/**
 * Looks for a session once at start-up; then sign-in until signed in. The sign-in screen
 * keeps the address, so a link to an item opens that item once signed in. Someone the
 * board holds at enrolment stays on the security page.
 */
function SignedIn() {
  const session = useSession();
  const location = useLocation();
  const started = useRef(false);
  useEffect(() => {
    if (started.current || session.checked) return;
    started.current = true;
    void session.restore();
  }, [session]);
  if (session.busy || (!session.checked && !session.isSignedIn)) {
    return (
      <Centered>
        <Spinner size={32} />
      </Centered>
    );
  }
  if (!session.isSignedIn) return <SignInScreen />;
  if (session.mustEnrol && location.pathname !== '/security') {
    return <Navigate to="/security" replace state={{ from: location.pathname + location.search }} />;
  }
  return <Outlet />;
}

/**
 * The org picker until an org is chosen. A link naming an org of the user (`?org=AC`, as
 * GitHub's return to `/#/settings/github` does) chooses it first, so the page
 * opens in that org rather than in the one chosen last.
 */
function WithOrg({ children }: { children: React.ReactNode }) {
  const session = useSession();
  const [params] = useSearchParams();
  const named = params.get('org');
  const match = named ? session.orgs.find((o) => o.key === named) : undefined;
  const switching = match != null && session.org?.key !== match.key;
  useEffect(() => {
    if (switching) session.selectOrg(match);
  }, [switching, match, session]);
  if (switching) {
    return (
      <Centered>
        <Spinner size={32} />
      </Centered>
    );
  }
  if (!session.org) return <OrgsScreen />;
  return <>{children}</>;
}

/** Takes the one-time code out of the address, so no history or bookmark keeps it. */
function dropCodeFromAddress(): void {
  const { pathname, search, hash } = window.location;
  const [route, query = ''] = hash.split('?');
  const params = new URLSearchParams(query);
  params.delete('code');
  const rest = params.toString();
  window.history.replaceState(window.history.state, '', `${pathname}${search}${route}${rest ? `?${rest}` : ''}`);
}

/**
 * Trades a handoff code for a session, then opens the item the link names. A link that did
 * not work still leads to its item, where the person signs in as anyone else does. Someone
 * already signed in stays who they are: a link never swaps a live session, and a cookie is
 * found only by asking, so the board is asked first.
 */
function ExchangeScreen() {
  const session = useSession();
  const navigate = useNavigate();
  const [params] = useSearchParams();
  const code = params.get('code')?.trim() || null;
  const item = params.get('item')?.trim() || null;
  const itemPath = item ? `/items/${encodeURIComponent(item)}` : '/';
  const [error, setError] = useState<unknown>(null);
  const started = useRef(false);
  useEffect(() => {
    if (started.current) return;
    started.current = true;
    dropCodeFromAddress();
    if (!code) {
      navigate(itemPath, { replace: true });
      return;
    }
    void (async () => {
      if (!session.checked) await session.restore();
      if (session.isSignedIn) {
        navigate(itemPath, { replace: true });
        return;
      }
      try {
        const chosen = await session.exchange(code, item);
        navigate(chosen ? itemPath : '/', { replace: true });
      } catch (e) {
        setError(e);
      }
    })();
  }, [code, item, itemPath, navigate, session]);
  if (error != null) {
    return (
      <Centered>
        <div className="narrow-card">
          <h2>This sign-in link did not work</h2>
          <ErrorBody error={error} />
          <button className="btn filled" onClick={() => navigate(itemPath, { replace: true })}>
            Continue
          </button>
        </div>
      </Centered>
    );
  }
  return (
    <Centered>
      <Spinner size={32} />
    </Centered>
  );
}

/** An old `#/connections/<name>` link, kept working since the connections moved to the settings. */
function MovedToSettings({ section }: { section: string }) {
  const { name = '' } = useParams();
  const { search } = useLocation();
  return <Navigate to={`/settings/${section}/${encodeURIComponent(name)}${search}`} replace />;
}
