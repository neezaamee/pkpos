<?php

use App\Models\FbrCredential;
use App\Models\Location;
use App\Models\Tenant;
use App\Models\User;
use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\Hash;

uses(RefreshDatabase::class);

test('tenant config and catalog sync require sanctum authentication', function () {
    $this->getJson('/api/v1/tenant/config')->assertStatus(401);
    $this->getJson('/api/v1/catalog/sync')->assertStatus(401);
});

test('fbr credential model never serializes bearer_token', function () {
    $tenant = Tenant::create([
        'name' => 'Security Store',
        'slug' => 'security-store',
        'ntn' => '1234567-8',
        'strn' => '12-34-5678-001-99',
        'province' => 'Punjab',
        'is_active' => true,
    ]);

    $cred = FbrCredential::create([
        'tenant_id' => $tenant->id,
        'pos_id' => 'POS-SEC-01',
        'ntn' => '1234567-8',
        'strn' => '12-34-5678-001-99',
        'bearer_token' => 'super-secret-fbr-token',
    ]);

    $array = $cred->toArray();
    expect($array)->not->toHaveKey('bearer_token');
    expect($cred->bearer_token)->toBe('super-secret-fbr-token');
});

test('api login rejects deactivated users and suspended tenants', function () {
    $tenant = Tenant::create([
        'name' => 'Active Store',
        'slug' => 'active-store',
        'ntn' => '1234567-9',
        'strn' => '12-34-5678-001-98',
        'province' => 'Punjab',
        'is_active' => true,
    ]);

    $inactiveUser = User::create([
        'tenant_id' => $tenant->id,
        'name' => 'Inactive Cashier',
        'email' => 'inactive@store.test',
        'password' => Hash::make('password123'),
        'role' => 'cashier',
        'is_active' => false,
    ]);

    $this->postJson('/api/v1/login', [
        'email' => 'inactive@store.test',
        'password' => 'password123',
    ])->assertStatus(403);

    $inactiveUser->update(['is_active' => true]);
    $tenant->update(['suspended_at' => now()]);

    $this->postJson('/api/v1/login', [
        'email' => 'inactive@store.test',
        'password' => 'password123',
    ])->assertStatus(403);
});

test('superadmin with 2fa enabled must provide valid two_factor_code at login', function () {
    $secret = User::generateBase32Secret(16);
    $admin = User::create([
        'tenant_id' => null,
        'name' => 'Root Admin',
        'email' => 'root2fa@pkpos.test',
        'password' => Hash::make('password123'),
        'role' => 'owner',
        'super_admin' => true,
        'is_active' => true,
        'two_factor_secret' => $secret,
        'two_factor_confirmed_at' => now(),
    ]);

    // Missing 2FA code is rejected
    $this->post('/login', [
        'email' => 'root2fa@pkpos.test',
        'password' => 'password123',
    ])->assertSessionHasErrors('two_factor_code');

    $this->assertGuest();

    // Valid TOTP code succeeds
    $totp = $admin->calculateTotp($secret, (int) floor(time() / 30));
    $this->post('/login', [
        'email' => 'root2fa@pkpos.test',
        'password' => 'password123',
        'two_factor_code' => $totp,
    ])->assertRedirect(route('superadmin.dashboard'));

    $this->assertAuthenticatedAs($admin);
});

test('emergency migrate route rejects unauthenticated requests even with app key token', function () {
    $this->get('/superadmin/emergency-migrate?token=' . urlencode((string) config('app.key')))
        ->assertRedirect(route('login'));
});

test('desktop and android download routes redirect to published release urls', function () {
    \App\Models\Release::create([
        'version' => '0.1.1',
        'release_channel' => 'stable',
        'target_platform' => 'desktop_windows',
        'title' => 'Desktop v0.1.1',
        'download_url' => 'https://github.com/neezaamee/pkpos/releases/download/v0.1.1/PK-POS-v0.1.1.exe',
        'is_published' => true,
        'published_at' => now(),
    ]);

    \App\Models\Release::create([
        'version' => '0.1.1',
        'release_channel' => 'stable',
        'target_platform' => 'android',
        'title' => 'Android v0.1.1',
        'download_url' => 'https://github.com/neezaamee/pkpos/releases/download/v0.1.1/PK-POS-v0.1.1.apk',
        'is_published' => true,
        'published_at' => now(),
    ]);

    $this->get('/downloads/desktop')
        ->assertRedirect('https://github.com/neezaamee/pkpos/releases/download/v0.1.1/PK-POS-v0.1.1.exe');

    $this->get('/downloads/android')
        ->assertRedirect('https://github.com/neezaamee/pkpos/releases/download/v0.1.1/PK-POS-v0.1.1.apk');

    $this->getJson('/api/v1/version/check?current_version=0.1.0&target_platform=android')
        ->assertOk()
        ->assertJson([
            'latest_version' => '0.1.1',
            'is_outdated' => true,
            'download_url' => 'https://github.com/neezaamee/pkpos/releases/download/v0.1.1/PK-POS-v0.1.1.apk',
        ]);
});
