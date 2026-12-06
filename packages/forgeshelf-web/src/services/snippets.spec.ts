import { describe, expect, it } from 'vitest';

import { aptSnippet, rpmSnippet, TOKEN_PLACEHOLDER } from '@/services/snippets';

describe('installation snippets', () => {
  it('writes a deb822 source signed by the instance key', () => {
    const s = aptSnippet({ root: 'https://pkg.example/apt', channel: 'stable', name: 'forgeshelf', token: null });
    expect(s).toContain('curl -fsSL https://pkg.example/apt/public.key | sudo tee /etc/apt/keyrings/forgeshelf.asc');
    expect(s).toContain('URIs: https://pkg.example/apt\nSuites: stable\nComponents: main');
    expect(s).toContain('Signed-By: /etc/apt/keyrings/forgeshelf.asc');
    expect(s).not.toContain('auth.conf');
    expect(s.endsWith('sudo apt update')).toBe(true);
  });

  it('adds apt credentials, naming the scheme over plain http', () => {
    const https = aptSnippet({ root: 'https://pkg.example/apt', channel: 'prerelease', name: 'f', token: TOKEN_PLACEHOLDER });
    expect(https).toContain('machine pkg.example\nlogin token\npassword <TOKEN>');
    expect(https).toContain('Suites: prerelease');
    expect(https).toContain('sudo chmod 600 /etc/apt/auth.conf.d/f.conf');
    const http = aptSnippet({ root: 'http://10.0.0.2:8080/s/team/apt', channel: 'stable', name: 'f', token: 'x' });
    expect(http).toContain('machine http://10.0.0.2:8080\n');
  });

  it('writes a dnf repository with signed metadata', () => {
    const s = rpmSnippet({ root: 'https://pkg.example/rpm', channel: 'stable', name: 'forgeshelf', token: null });
    expect(s).toContain('baseurl=https://pkg.example/rpm/stable');
    expect(s).toContain('repo_gpgcheck=1\ngpgcheck=0\ngpgkey=https://pkg.example/rpm/public.key');
    expect(s).not.toContain('password');
    const withToken = rpmSnippet({ root: 'https://pkg.example/rpm', channel: 'stable', name: 'forgeshelf', token: 'T' });
    expect(withToken).toContain('username=token\npassword=T\nEOF\nsudo chmod 600 /etc/yum.repos.d/forgeshelf.repo');
  });
});
