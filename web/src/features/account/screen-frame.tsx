// A screen that stands as its own page (top bar, title, account menu) or as a page of the
// settings, where the settings draw the title and the screen keeps only its actions.

import type { ReactNode } from 'react';
import { AccountMenu } from './account';
import { PageTitle, TopBar } from '../../shared/ui/common';

export function ScreenFrame({
  embedded = false,
  title,
  leading,
  actions,
  children,
}: {
  /** Inside the settings: no top bar, the actions on a row of their own. */
  embedded?: boolean;
  title: string;
  leading?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
}) {
  if (embedded) {
    return (
      <div className="embedded-screen">
        {(leading || actions) && (
          <div className="embedded-actions">
            {leading}
            <span className="embedded-actions-end">{actions}</span>
          </div>
        )}
        {children}
      </div>
    );
  }
  return (
    <div className="page">
      <TopBar
        leading={leading}
        title={<PageTitle title={title} />}
        actions={
          <>
            {actions}
            <AccountMenu />
          </>
        }
      />
      <div className="page-body">{children}</div>
    </div>
  );
}
