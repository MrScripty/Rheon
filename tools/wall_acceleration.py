"""Compare two forcing schedules for a one-dimensional laminar wall column.

Accelerate fluid from rest at 1 m/s² between a stationary wall and a
symmetry plane. The wall-normal grid and explicit outer links match the
aligned plate test. This isolated calculation never advances 3D pressure.
"""

import csv
import math
import sys


RHO, MU, HEIGHT, END = 2., 0.02, 0.5, 0.0125
GRIDS = (16, 24, 32, 48, 64, 96, 128)


def reference():
    """Finite-channel impulse and final shear from the sine eigenfunctions."""
    # Steady u = (Hy - y²/2)/nu. Subtract its freely decaying sine series.
    # The integrated steady deficit is rho H³ / (3 nu). The last retained
    # transient mode has already decayed by more than 10^34 at END.
    nu = MU / RHO
    modes = [(j + 0.5)*math.pi/HEIGHT for j in range(128)]
    terms = [(math.exp(-nu*END*k*k), k*k) for k in modes]
    shear = HEIGHT - 2/HEIGHT * math.fsum(e/q for e, q in terms)
    impulse = math.fsum([HEIGHT*END, -HEIGHT**3/(3*nu)] +
                        [2*e/(nu*HEIGHT*q*q) for e, q in terms])
    return RHO*impulse, RHO*shear


def partition(n):
    """Refine exactly 1/64 m and include four whole parents in the solve."""
    if n not in GRIDS:
        raise ValueError("Unsupported grid")
    h = 1/n
    widths = [h/32]*(n//2)
    whole, rest = divmod(n, 64)
    if rest:
        widths.append(h*(1-rest/64))
    widths.extend([h]*(n//2 - whole - int(rest > 0)))
    implicit = len(widths) - (n//2 - 4)
    return widths, implicit


def stages(mass, links, u, dt, acceleration):
    """Solve the coupled Radau IIA stages on the refined part of the column."""
    # Use complex arithmetic directly. The real and imaginary parts of
    # v + i (v-w) sqrt(2)/4 encode the two stages v and w. Constant
    # acceleration contributes dt M a to the real right-hand side.
    lam = complex(2, math.sqrt(2))
    last = len(mass)-1
    source, upper = [], []
    for i, m in enumerate(mass):
        left = dt*links[i]
        right = dt*links[i+1] if i < last else 0.
        diagonal = lam*m + left + right
        rhs = m*(lam*u[i] + dt*acceleration)
        if i:
            diagonal -= left*upper[-1]
            rhs += left*source[-1]
        source.append(rhs/diagonal)
        upper.append(right/diagonal)
    for i in range(last-1, -1, -1):
        source[i] += upper[i]*source[i+1]
    return [z.real for z in source], [z.real - 2*math.sqrt(2)*z.imag for z in source]


def advance(n, steps, coupled):
    if steps not in (48, 96, 192):
        raise ValueError("Unsupported step count")
    width, count = partition(n)
    mass = [RHO*w for w in width]
    links = [2*MU/(a+b) for a, b in zip([0.] + width, width)]
    dt = END/steps
    u = [0.]*len(width)
    impulse, work, loss, damping, correction = 0., 0., 0., 0., 0.
    momentum_error = energy_error = 0.
    for step in range(steps):
        # Apply exterior links once in equal and opposite pairs.
        delta = [0.]*len(u)
        for i in range(count, len(u)):
            amount = dt*links[i]*(u[i]-u[i-1])
            delta[i-1] += amount/mass[i-1]
            delta[i] -= amount/mass[i]
            loss += amount*(u[i]-u[i-1])
        correction += 0.5*math.fsum(m*d*d for m, d in zip(mass, delta))
        start = [v+d for v, d in zip(u, delta)]
        v, w = stages(mass[:count], links[:count], start[:count], dt, float(coupled))
        impulse += dt*links[0]*(0.75*v[0]+0.25*w[0])
        for stage, weight in ((v, 0.75), (w, 0.25)):
            loss += dt*weight*math.fsum(k*(r-l)**2 for k, l, r in zip(links, [0.] + stage, stage))
        damping += math.fsum(m*(3*a-b-2*c)**2/8 for m, a, b, c in zip(mass, v, w, start))
        if coupled:
            work += dt*math.fsum(m*(0.75*a+0.25*b) for m, a, b in zip(mass, v, w))
            u[:count] = w
        else:
            work += dt*math.fsum(m*(b+dt/2) for m, b in zip(mass, w))
            u[:count] = [b+dt for b in w]
        for i in range(count, len(u)):
            work += dt*mass[i]*(start[i]+dt/2)
            u[i] = start[i]+dt
        momentum = math.fsum(m*x for m, x in zip(mass, u))
        energy = 0.5*math.fsum(m*x*x for m, x in zip(mass, u))
        momentum_error = max(momentum_error, abs(momentum+impulse-RHO*HEIGHT*(step+1)*dt))
        energy_error = max(energy_error, abs(energy-work+loss+damping-correction))
    exact_impulse, exact_end = reference()
    end = links[0]*u[0]
    if not (momentum_error < 1e-13 and energy_error < 1e-14 and work > 0 and loss >= correction >= 0):
        raise ValueError(f"Column balance failed for {n} cells/m, {steps} steps")
    return dict(n=n, steps=steps, forcing="stages" if coupled else "after",
                impulse_pa_s=impulse, end_pa=end, impulse_rel=impulse/exact_impulse-1,
                end_rel=end/exact_end-1, work_j_m2=work, loss_j_m2=loss,
                damping_j_m2=damping, correction_j_m2=correction,
                momentum_error_pa_s=momentum_error, energy_error_j_m2=energy_error)


def main():
    rows = [advance(n, steps, coupled) for steps in (48, 96, 192)
            for n in GRIDS for coupled in (False, True)]
    writer = csv.DictWriter(sys.stdout, fieldnames=rows[0], lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)


if __name__ == "__main__":
    main()
