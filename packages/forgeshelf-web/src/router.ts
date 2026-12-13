import {
  createRouter,
  createWebHistory,
  type RouteLocationNormalized,
  type RouteLocationRaw,
  type RouteRecordRaw,
} from 'vue-router';

import MainLayout from '@/layouts/MainLayout.vue';

declare module 'vue-router' {
  interface RouteMeta {
    /** Reachable without a session (login page). */
    public?: boolean;
  }
}

export const routes: RouteRecordRaw[] = [
  {
    path: '/login',
    name: 'login',
    component: () => import('@/views/LoginView.vue'),
    meta: { public: true },
  },
  {
    path: '/',
    component: MainLayout,
    children: [
      { path: '', name: 'home', component: () => import('@/views/DashboardView.vue') },
      { path: 'sources', name: 'sources', component: () => import('@/views/SourcesView.vue') },
      { path: 'repositories', name: 'repositories', component: () => import('@/views/RepositoriesView.vue') },
      { path: 'tokens', name: 'tokens', component: () => import('@/views/TokensView.vue') },
      { path: 'api-tokens', name: 'api-tokens', component: () => import('@/views/ApiTokensView.vue') },
      { path: 'cache', name: 'cache', component: () => import('@/views/CacheView.vue') },
      { path: 'notifications', name: 'notifications', component: () => import('@/views/NotificationsView.vue') },
      { path: 'tasks', name: 'tasks', component: () => import('@/views/TasksView.vue') },
      { path: 'users', name: 'users', component: () => import('@/views/UsersView.vue') },
      { path: 'settings', name: 'settings', component: () => import('@/views/SettingsView.vue') },
      {
        path: 'sources/:id',
        name: 'source',
        component: () => import('@/views/SourceDetailView.vue'),
        props: true,
      },
    ],
  },
  { path: '/:pathMatch(.*)*', redirect: { name: 'home' } },
];

/** Guard: private pages need a session (back to them after login); the
 *  login page is skipped when already signed in. */
export function authGuard(
  to: RouteLocationNormalized,
  isAuthenticated: boolean
): RouteLocationRaw | true {
  if (!to.meta.public && !isAuthenticated) {
    return { name: 'login', query: to.fullPath === '/' ? {} : { redirect: to.fullPath } };
  }
  if (to.name === 'login' && isAuthenticated) {
    return { name: 'home' };
  }
  return true;
}

export default createRouter({
  history: createWebHistory(),
  routes,
});
