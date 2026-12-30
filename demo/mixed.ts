export interface Cart {
  subtotal: number
  coupon?: boolean
  items: number
}

export interface Delivery {
  distance: number
  pickup?: boolean
}

export function price(cart: Cart) {
  return cart.coupon ? cart.subtotal - 5 : cart.subtotal
}

export function shipping(delivery: Delivery) {
  return delivery.pickup ? 0 : delivery.distance * 2
}
