import { describe, expect, it } from 'vitest';

import { alpineSnippet, appimageSnippet, aptSnippet, archSnippet, rpmSnippet, TOKEN_PLACEHOLDER } from '@/services/snippets';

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

  it('adds an Alpine repository with its key, the token in the URL when private', () => {
    const target = { root: 'https://pkg.example/alpine', channel: 'stable' as const, name: 'forgeshelf', token: null };
    const open = alpineSnippet(target, 'forgeshelf-0123abcd');
    expect(open).toContain('wget -qO /etc/apk/keys/forgeshelf-0123abcd.rsa.pub https://pkg.example/alpine/forgeshelf-0123abcd.rsa.pub');
    expect(open).toContain("echo 'https://pkg.example/alpine/stable' >> /etc/apk/repositories");
    const closed = alpineSnippet({ ...target, token: TOKEN_PLACEHOLDER }, 'forgeshelf-0123abcd');
    expect(closed).toContain("echo 'https://token:<TOKEN>@pkg.example/alpine/stable'");
  });

  it('adds a pacman repository whose database is signed', () => {
    const target = { root: 'https://pkg.example/arch', channel: 'stable' as const, name: 'forgeshelf', token: null };
    const s = archSnippet(target, 'ABCD1234');
    expect(s).toContain('curl -fsSL https://pkg.example/arch/public.key | sudo pacman-key --add -');
    expect(s).toContain('sudo pacman-key --lsign-key ABCD1234');
    expect(s).toContain('[forgeshelf]\nSigLevel = PackageNever DatabaseRequired\nServer = https://pkg.example/arch/stable/$arch');
    expect(archSnippet({ ...target, token: TOKEN_PLACEHOLDER }, 'X')).toContain('Server = https://token:<TOKEN>@pkg.example/arch/stable/$arch');
  });

  it('points at the AppImage index and the newest AppImage of an application', () => {
    const target = { root: 'https://pkg.example/appimage', channel: 'stable' as const, name: 'forgeshelf', token: null };
    const s = appimageSnippet(target);
    expect(s).toContain('curl -fsSL https://pkg.example/appimage/stable/index.json');
    expect(s).toContain('https://pkg.example/appimage/stable/latest/<Name>-x86_64.AppImage');
    expect(appimageSnippet({ ...target, token: TOKEN_PLACEHOLDER })).toContain('curl -fsSL -u token:<TOKEN>');
  });
});
