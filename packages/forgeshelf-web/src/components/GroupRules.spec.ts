import type { GroupRule } from '@forgeshelf/client';
import { flushPromises, mount } from '@vue/test-utils';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { defineComponent, h } from 'vue';
import { createVuetify } from 'vuetify';

import GroupRules from '@/components/GroupRules.vue';
import i18n from '@/plugins/i18n';
import { client } from '@/services/client';
import { signInAs } from '@/test/session';

const Inline = defineComponent({
  setup: (_, { slots }) => () => h('div', [slots.activator?.({ props: {} }), slots.default?.()]),
});

function rule(group: string, overrides: Partial<GroupRule> = {}): GroupRule {
  return { id: `r-${group}`, provider: 'oidc', group, deprecated: false, createdAt: new Date().toISOString(), ...overrides };
}

const targets = [{ value: 'shelf:sh1', title: 'Repository apt/default' }];

async function mountRules(rules: GroupRule[], role: 'admin' | 'user' = 'admin') {
  const auth = signInAs();
  auth.$patch({ user: { ...auth.user!, role } });
  vi.spyOn(client, 'listGroupRules').mockResolvedValue(rules);
  const wrapper = mount(GroupRules, {
    props: { targets },
    global: { plugins: [createVuetify(), i18n], stubs: { VDialog: Inline } },
  });
  await flushPromises();
  return wrapper;
}

describe('GroupRules', () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    i18n.global.locale.value = 'en';
  });

  it('lists what each group gives', async () => {
    const wrapper = await mountRules([
      rule('admins', { role: 'admin' }),
      rule('mobile', { object: 'shelf', objectId: 'sh1', level: 'admin' }),
      rule('acme/ops', { provider: 'github', object: 'instance', level: 'maintain' }),
    ]);
    expect(wrapper.get('[data-test="rule-admins"] [data-test="rule-gives"]').text()).toBe('Administrator role');
    expect(wrapper.get('[data-test="rule-mobile"] [data-test="rule-gives"]').text()).toContain('apt/default');
    expect(wrapper.get('[data-test="rule-acme/ops"]').text()).toContain('GitHub');
  });

  it('marks LDAP rules on a short name as deprecated', async () => {
    const wrapper = await mountRules([
      rule('admins', { provider: 'ldap', role: 'admin', deprecated: true }),
      rule('cn=ops,ou=groups,dc=example,dc=org', { provider: 'ldap', role: 'admin' }),
    ]);
    expect(wrapper.findAll('[data-test="rule-deprecated"]')).toHaveLength(1);
    expect(wrapper.get('[data-test="rule-admins"]').text()).toContain('Short name');
  });

  it('says when there is no rule', async () => {
    const wrapper = await mountRules([]);
    expect(wrapper.get('[data-test="group-rules"]').text()).toContain('No rule');
  });

  it('adds a permission rule and an administrator rule', async () => {
    const create = vi.spyOn(client, 'createGroupRule').mockResolvedValue(rule('x'));
    const wrapper = await mountRules([]);
    await wrapper.get('[data-test="create-rule"]').trigger('click');
    expect(wrapper.get('[data-test="save-rule"]').attributes('disabled')).toBeDefined();
    await wrapper.get('[data-test="rule-group"] input').setValue(' platform ');
    await wrapper.get('[data-test="save-rule"]').trigger('submit');
    await flushPromises();
    expect(create).toHaveBeenCalledWith({ provider: 'oidc', group: 'platform', object: 'instance', level: 'read' });
    expect(wrapper.emitted('notify')?.[0]).toEqual(['Rule for platform added']);

    await wrapper.get('[data-test="create-rule"]').trigger('click');
    await wrapper.get('[data-test="rule-group"] input').setValue('admins');
    await wrapper.get('[data-test="rule-kind"] input[value="admin"]').setValue(true);
    await wrapper.get('form').trigger('submit');
    await flushPromises();
    expect(create).toHaveBeenLastCalledWith({ provider: 'oidc', group: 'admins', role: 'admin' });
  });

  it('leaves administrator rules to administrators', async () => {
    const wrapper = await mountRules([rule('admins', { role: 'admin' }), rule('dev', { object: 'instance', level: 'read' })], 'user');
    expect(wrapper.find('[data-test="rule-admins"] [data-test="delete-rule"]').exists()).toBe(false);
    expect(wrapper.find('[data-test="rule-dev"] [data-test="delete-rule"]').exists()).toBe(true);
    await wrapper.get('[data-test="create-rule"]').trigger('click');
    expect(wrapper.get('[data-test="rule-kind"] input[value="admin"]').attributes('disabled')).toBeDefined();
  });

  it('deletes a rule after confirmation', async () => {
    const remove = vi.spyOn(client, 'deleteGroupRule').mockResolvedValue();
    const wrapper = await mountRules([rule('admins', { role: 'admin' })]);
    await wrapper.get('[data-test="delete-rule"]').trigger('click');
    await wrapper.get('[data-test="confirm"]').trigger('click');
    await flushPromises();
    expect(remove).toHaveBeenCalledWith('r-admins');
  });
});
