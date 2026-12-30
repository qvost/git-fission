const assert = require('node:assert/strict')
const { price, shipping } = require('./build/cart.js')

const cart = { subtotal: 35, items: 2 }
const delivery = { distance: 10 }
switch (process.argv[2]) {
  case 'baseline':
    assert.equal(price(cart), 35)
    assert.equal(shipping(delivery), 20)
    break
  case 'coupon':
    assert.equal(price({ ...cart, coupon: true }), 30)
    break
  case 'pickup':
    assert.equal(shipping({ ...delivery, pickup: true }), 0)
    break
  default:
    process.exit(127)
}
