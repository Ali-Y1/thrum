import { ChartLine, LayoutGrid, Map as MapIcon, MessageCircleQuestionMark, MessageSquare, Repeat, Settings } from 'lucide-react';
import type { ReactNode } from 'react';
import { Navigate, NavLink, Outlet } from 'react-router-dom';
import { useChatAvailable } from '../features/chat/chat';
import { awaitsStaff } from '../api/models';
import { useOpenDecisions } from '../features/decisions/decisions';
import { useProposedFindings } from '../features/routines/routines';
import { useSession } from '../shared/providers';

const items = { to: '/', icon: LayoutGrid, label: 'Items', end: true };
// Shown when the org's chat answers for the caller: an org without a chat file has none.
const chat = { to: '/chat', icon: MessageSquare, label: 'Chat', end: false };

const staffDestinations = [
  { to: '/decisions', icon: MessageCircleQuestionMark, label: 'Decisions', end: false },
  { to: '/routines', icon: Repeat, label: 'Routines', end: false },
  { to: '/feature-map', icon: MapIcon, label: 'Feature map', end: false },
  { to: '/insights', icon: ChartLine, label: 'Insights', end: false },
  { to: '/settings', icon: Settings, label: 'Settings', end: false },
];

/**
 * One org: items for everyone, the chat for those its file lists; decisions, routines, the
 * feature map, insights and settings for staff (connections, runners and secrets are pages of
 * the settings).
 */
export function OrgShell() {
  const session = useSession();
  const org = session.org!;
  // Staff only; the badge counts the open ones but those the board settles.
  const decisions = useOpenDecisions(org.key);
  const open = (decisions.data ?? []).filter(awaitsStaff).length;
  // Staff only; the badge counts the routines' findings that wait.
  const findings = useProposedFindings(org.key);
  const waiting = findings.data?.length ?? 0;
  const chatAvailable = useChatAvailable(org.key);
  if (!session.isStaff && !chatAvailable) {
    return (
      <div className="shell">
        <main className="shell-main">
          <Outlet />
        </main>
      </div>
    );
  }
  const destinations = session.isStaff
    ? [items, ...(chatAvailable ? [chat] : []), ...staffDestinations]
    : [items, chat];
  return (
    <div className={session.isStaff ? 'shell staff' : 'shell railed'}>
      <nav className="nav" aria-label="Sections">
        <span className="avatar nav-org" title={org.name} data-testid="rail.org">
          {org.key[0] ?? '?'}
        </span>
        {destinations.map(({ to, icon: Icon, label, end }) => (
          <NavLink key={to} to={to} end={end} className="nav-link" data-testid={`nav.${label.toLowerCase()}`}>
            <span className="nav-indicator">
              <Icon size={22} aria-hidden />
              {to === '/decisions' && open > 0 && (
                <span className="badge nav-badge" aria-label={`${open} open`} data-testid="nav.decisions.badge">
                  {open}
                </span>
              )}
              {to === '/routines' && waiting > 0 && (
                <span className="badge nav-badge" aria-label={`${waiting} waiting`} data-testid="nav.routines.badge">
                  {waiting}
                </span>
              )}
            </span>
            <span className="nav-label">{label}</span>
          </NavLink>
        ))}
      </nav>
      <main className="shell-main">
        <Outlet />
      </main>
    </div>
  );
}

/** Staff pages; anyone else goes back to the items. */
export function StaffOnly({ children }: { children: ReactNode }) {
  const session = useSession();
  if (!session.isStaff) return <Navigate to="/" replace />;
  return <>{children}</>;
}
