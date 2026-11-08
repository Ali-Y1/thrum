import { ChevronRight, RefreshCw } from 'lucide-react';
import { humanize } from '../../api/models';
import { AccountMenu } from './account';
import { IconButton, Readable, TopBar } from '../../shared/ui/common';
import { useSession, useShowError } from '../../shared/providers';

/** Picks an org; the choice is remembered for the next start. */
export function OrgsScreen() {
  const session = useSession();
  const showError = useShowError();
  const orgs = session.orgs;
  return (
    <div className="page">
      <TopBar
        title={<h1>Organizations</h1>}
        actions={
          <>
            <IconButton
              icon={RefreshCw}
              label="Refresh"
              onClick={() => session.reloadOrgs().catch((e: unknown) => void showError(e))}
            />
            <AccountMenu />
          </>
        }
      />
      <div className="page-body">
        {orgs.length === 0 ? (
          <p className="centered-text">
            You are not a member of any organization yet. Ask the organization staff to add you.
          </p>
        ) : (
          <Readable width={640}>
            <div className="stack">
              {orgs.map((o) => (
                <button key={o.key} className="card row-card" onClick={() => session.selectOrg(o)} data-testid={`org.${o.key}`}>
                  <span className="avatar">{o.key[0] ?? '?'}</span>
                  <span className="row-card-text">
                    <span className="title">{o.name}</span>
                    <span className="muted small">
                      {o.key} · {humanize(o.role)}
                    </span>
                  </span>
                  <ChevronRight size={20} aria-hidden />
                </button>
              ))}
            </div>
          </Readable>
        )}
      </div>
    </div>
  );
}
