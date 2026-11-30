import { describe, it, expect, beforeEach, vi } from 'vitest';
import { create, type StoreApi, type UseBoundStore } from 'zustand';

vi.mock('../storeLogger', () => ({
  logInstallStart: vi.fn(),
  logInstallEnd: vi.fn(),
  logAppStart: vi.fn(),
  logAppStop: vi.fn(),
}));

import { createAppsSlice } from '../slices/appsSlice';
import type { AppState } from '../../types/store';

type Store = UseBoundStore<StoreApi<AppState>>;
let store: Store;
const apps = [{ name: 'a' }];

beforeEach(() => {
  store = create<AppState>()(
    (set, get, api) => createAppsSlice(set, get, api) as unknown as AppState
  ) as Store;
});

describe('setAppsCatalogPreview', () => {
  it('shows the first catalog during an empty initial load, cleared when loading ends', () => {
    store.getState().setAppsLoading(true);
    const start = store.getState().availableApps;
    store.getState().setAppsCatalogPreview(apps, start);
    store.getState().setAppsCatalogPreview([{ name: 'b' }], start);
    expect(store.getState().appsCatalogPreview).toEqual(apps);

    store.getState().setAppsLoading(false);
    expect(store.getState().appsCatalogPreview).toEqual([]);
  });

  it('ignores a preview when not loading', () => {
    store.getState().setAppsCatalogPreview(apps, store.getState().availableApps);
    expect(store.getState().appsCatalogPreview).toEqual([]);
  });

  it('ignores a late preview from a fetch started before clearApps', () => {
    const staleStart = store.getState().availableApps;
    store.getState().clearApps();
    store.getState().setAppsLoading(true);
    store.getState().setAppsCatalogPreview(apps, staleStart);
    expect(store.getState().appsCatalogPreview).toEqual([]);
  });

  it('ignores a preview when cached apps are already shown', () => {
    store.getState().setAvailableApps(apps);
    store.getState().setAppsLoading(true);
    store.getState().setAppsCatalogPreview([{ name: 'b' }], store.getState().availableApps);
    expect(store.getState().appsCatalogPreview).toEqual([]);
  });
});
