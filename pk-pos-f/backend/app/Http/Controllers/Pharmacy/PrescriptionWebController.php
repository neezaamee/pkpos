<?php

namespace App\Http\Controllers\Pharmacy;

use App\Http\Controllers\Controller;
use App\Models\Prescription;
use Illuminate\Http\Request;
use Inertia\Inertia;
use Inertia\Response;

class PrescriptionWebController extends Controller
{
    /**
     * Display listing of recorded doctor prescriptions.
     */
    public function index(Request $request): Response
    {
        $this->authorizeStaffOrSuperAdmin($request);

        $tenant = $this->requireTenant($request);
        $search = $request->query('search');

        $query = Prescription::with(['sale', 'dispensedByUser', 'narcoticEntries'])
            ->where('tenant_id', $tenant->id);

        if ($search) {
            $query->where(function ($q) use ($search) {
                $q->whereLike('patient_name', "%{$search}%")
                    ->orWhereLike('patient_phone', "%{$search}%")
                    ->orWhereLike('patient_cnic', "%{$search}%")
                    ->orWhereLike('doctor_name', "%{$search}%")
                    ->orWhereLike('doctor_pmdc_number', "%{$search}%")
                    ->orWhereHas('sale', function ($sq) use ($search) {
                        $sq->whereLike('sale_number', "%{$search}%");
                    });
            });
        }

        $prescriptions = $query->orderBy('prescription_date', 'desc')
            ->paginate(20)
            ->withQueryString();

        return Inertia::render('Pharmacy/Prescriptions/Index', [
            'prescriptions' => $prescriptions,
            'filters' => [
                'search' => $search,
            ],
        ]);
    }

    /**
     * Display a specific prescription and its dispensed medicines.
     */
    public function show(Request $request, string $id): Response
    {
        $this->authorizeStaffOrSuperAdmin($request);

        $tenant = $this->requireTenant($request);
        $prescription = Prescription::with([
            'sale.items.product',
            'sale.items.batch',
            'dispensedByUser',
            'narcoticEntries.product',
            'narcoticEntries.batch',
        ])
            ->where('tenant_id', $tenant->id)
            ->where('id', $id)
            ->firstOrFail();

        return Inertia::render('Pharmacy/Prescriptions/Show', [
            'prescription' => $prescription,
        ]);
    }

    protected function authorizeAccess(Request $request): void
    {
        $this->authorizeStaffOrSuperAdmin($request);
    }
}
