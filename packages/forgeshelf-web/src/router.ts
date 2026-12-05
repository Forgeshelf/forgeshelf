import { createRouter, createWebHistory, type RouteRecordRaw } from 'vue-router';

import MainLayout from '@/layouts/MainLayout.vue';

export const routes: RouteRecordRaw[] = [
  {
    path: '/',
    component: MainLayout,
    children: [{ path: '', name: 'home', component: () => import('@/views/HomeView.vue') }],
  },
  { path: '/:pathMatch(.*)*', redirect: { name: 'home' } },
];

export default createRouter({
  history: createWebHistory(),
  routes,
});
