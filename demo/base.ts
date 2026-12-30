export interface Cart {
  subtotal: number
  items: number
}

export interface Delivery {
  distance: number
}

export function price(cart: Cart) {
  return cart.subtotal
}

export function shipping(delivery: Delivery) {
  return delivery.distance * 2
}
