import type { ReactElement, ReactNode } from "react";
import type { RenderOptions } from "@testing-library/react";
import { render } from "@testing-library/react";
import {
  createMemoryRouter,
  MemoryRouter,
  Outlet,
  RouterProvider,
} from "react-router-dom";
import { ToastContainer } from "@/components/common/Toast";
import { I18nProvider } from "@/lib/i18n";

interface ProvidersRenderOptions extends Omit<RenderOptions, "wrapper"> {
  route?: string;
}

export function renderWithProviders(
  ui: ReactElement,
  { route = "/", ...options }: ProvidersRenderOptions = {}
) {
  function Wrapper({ children }: { children: ReactNode }) {
    return (
      <I18nProvider>
        <MemoryRouter initialEntries={[route]}>{children}</MemoryRouter>
      </I18nProvider>
    );
  }

  return render(ui, { wrapper: Wrapper, ...options });
}

/// 用真正的数据路由渲染页面（`useBlocker` 需要），中文界面，带提示条。
export function renderPage(
  page: ReactElement,
  { path = "/", route = path }: { path?: string; route?: string } = {}
) {
  localStorage.setItem("agentgate_locale", "zh");
  const router = createMemoryRouter(
    [
      {
        element: (
          <>
            <Outlet />
            <ToastContainer />
          </>
        ),
        children: [
          { path, element: page },
          { path: "*", element: <p>别的页面</p> },
        ],
      },
    ],
    { initialEntries: [route] }
  );
  return {
    router,
    ...render(
      <I18nProvider>
        <RouterProvider router={router} />
      </I18nProvider>
    ),
  };
}
