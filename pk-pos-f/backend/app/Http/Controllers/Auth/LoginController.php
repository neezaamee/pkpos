<?php

namespace App\Http\Controllers\Auth;

use App\Http\Controllers\Controller;
use Illuminate\Http\RedirectResponse;
use Illuminate\Http\Request;
use Illuminate\Support\Facades\Auth;
use Illuminate\Validation\ValidationException;
use Inertia\Inertia;
use Inertia\Response;

class LoginController extends Controller
{
    /**
     * Show the login screen.
     */
    public function create(): Response|RedirectResponse
    {
        if (Auth::check()) {
            if (Auth::user()->super_admin) {
                return redirect()->route('superadmin.dashboard');
            }

            return redirect()->route('dashboard');
        }

        return Inertia::render('Auth/Login');
    }

    /**
     * Handle an incoming authentication request.
     */
    public function store(Request $request): RedirectResponse
    {
        $credentials = $request->validate([
            'email' => ['required', 'string', 'email'],
            'password' => ['required', 'string'],
        ]);

        if (! Auth::attempt($credentials, $request->boolean('remember'))) {
            throw ValidationException::withMessages([
                'email' => __('These credentials do not match our records.'),
            ]);
        }

        $user = Auth::user();

        // Check if tenant is suspended
        if ($user->tenant_id && $user->tenant?->isSuspended()) {
            Auth::guard('web')->logout();
            $request->session()->invalidate();
            $request->session()->regenerateToken();

            throw ValidationException::withMessages([
                'email' => __('Tenant suspended'),
            ]);
        }

        // Check if staff user is deactivated
        if ($user->super_admin && ! $user->is_active) {
            Auth::guard('web')->logout();
            $request->session()->invalidate();
            $request->session()->regenerateToken();

            throw ValidationException::withMessages([
                'email' => __('Your staff account has been deactivated.'),
            ]);
        }

        // Enforce 2FA challenge if configured on the account
        if ($user->hasTwoFactorEnabled()) {
            $code = (string) $request->input('two_factor_code', '');
            if ($code === '' || ! $user->verifyTwoFactorCode($code)) {
                Auth::guard('web')->logout();

                throw ValidationException::withMessages([
                    'two_factor_code' => $code === ''
                        ? __('Enter your 6-digit authenticator or recovery code to sign in.')
                        : __('The provided two-factor authentication code is invalid.'),
                ]);
            }
        }

        $request->session()->regenerate();

        if ($user->super_admin) {
            $request->session()->forget('url.intended');
            if ($user->two_factor_enforced && ! $user->hasTwoFactorEnabled()) {
                return redirect()->route('superadmin.security.index')
                    ->with('error', 'Two-factor authentication is mandatory for your account. Please complete setup.');
            }

            return redirect()->route('superadmin.dashboard');
        }

        return redirect()->intended(route('dashboard'));
    }

    /**
     * Destroy an authenticated session.
     */
    public function destroy(Request $request): RedirectResponse
    {
        Auth::guard('web')->logout();

        $request->session()->invalidate();
        $request->session()->regenerateToken();

        return redirect()->route('login');
    }
}
